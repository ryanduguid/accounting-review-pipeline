// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Deterministic two-entity, single-currency reciprocal loan-account tie-out
//! with Division 7A screening indicators and TPB(GS) 55/2026 evidence output.
//! All caller-supplied identifiers undergo format and heuristic PII screening
//! only; callers must sanitise source inputs upstream.

use crate::{
    Result, audit_log,
    clearing_tieout::{
        format_cents, has_digit_run_pii, is_item_id_segment, read_input_no_follow,
        resolve_output_paths, validate_account_code, write_atomic,
    },
    entity_register::check_allowed_keys,
    isodate::{self, Date},
    pyjson,
    pyjson::Json,
};
use num_traits::ToPrimitive;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    path::Path,
};

pub const MATCHING_POLICY_VERSION: &str = "inter-entity-tieout-v1";
pub const DIGEST_SCOPE_NOTICE: &str = "evidence_sha256 proves content integrity of evidence_payload only; it does not prove authorship, authorisation, accounting accuracy or segregation of duties.";
const REVIEW_NOTICE: &str = "This workpaper is a review aid only. It does not approve a close, make a Division 7A legal determination, calculate deemed dividends or generate elimination journals.";
const BENDEL_NOTICE: &str = "Commissioner of Taxation v Bendel [2026] HCA 18: a mere unpaid present entitlement (UPE) cannot automatically be treated as a Division 7A loan; Subdivision EA or separate arrangements may still require practitioner review.";
const NO_INDICATOR_NOTICE: &str = "no_screening_indicator_detected does NOT confirm Division 7A does not apply; practitioner review of entity relationships, interposed entities, UPEs and statutory exceptions remains required.";
const TX_PREFIXES: &[&str] = &["TX", "JNL", "PMT", "TRF", "ADJ"];
const REF_PREFIXES: &[&str] = &["REF", "INV", "PMT", "TRF", "JNL", "LOAN"];
const EVIDENCE_TOKENS: &[&str] = &[
    "bank_transfer_receipt",
    "remittance_advice",
    "executed_loan_agreement",
    "board_minute",
    "journal_voucher",
    "none",
];
const ENTITY_TYPES: &[&str] = &[
    "private_company",
    "trust",
    "individual_associate",
    "partnership",
    "unknown",
];
const TRUST_CAPACITIES: &[&str] = &["corporate_trustee", "individual_trustee", "bare_trustee"];
const NON_TRUST_CAPACITY: &str = "own_capacity";
const ROOT_KEYS: &[&str] = &[
    "reporting_period",
    "period_start_date",
    "currency",
    "max_timing_days",
    "statutory_snapshot_id",
    "ai_involvement_declaration",
    "entities",
];
const ENTITY_KEYS: &[&str] = &[
    "entity_id",
    "counterparty_id",
    "entity_type",
    "tenant_id",
    "trustee_capacity",
    "reporting_period",
    "currency",
    "account_code",
    "opening_balance_cents",
    "closing_balance_cents",
    "accounts",
    "account_codes",
    "source_fingerprint",
    "loan_agreement_on_file",
    "is_upe_balance",
    "movements",
];
const ACCOUNT_KEYS: &[&str] = &[
    "account_code",
    "entity_id",
    "counterparty_id",
    "tenant_id",
    "trustee_capacity",
    "opening_balance_cents",
    "closing_balance_cents",
];
const MOVEMENT_KEYS: &[&str] = &[
    "tx_id",
    "account_code",
    "date",
    "amount_cents",
    "reference",
    "evidence",
    "out_of_scope",
];
const AI_DECLARATIONS: &[&str] = &[
    "none_declared",
    "ai_assisted_preparation_human_reviewed",
    "human_prepared_only",
];

#[derive(Clone, Debug)]
struct AccountBalance {
    account_code: String,
    opening_balance_cents: i64,
    closing_balance_cents: i64,
    computed_closing_cents: i64,
    rollforward_variance_cents: i64,
    movement_count: usize,
}

#[derive(Clone, Debug)]
struct Movement {
    tx_id: String,
    account_code: String,
    date_str: String,
    date: Date,
    amount_cents: i64,
    reference: String,
    evidence: Vec<String>,
    out_of_scope: bool,
}

impl Movement {
    fn has_corroboration(&self) -> bool {
        self.evidence.iter().any(|e| e != "none")
    }
}

#[derive(Clone, Debug)]
struct EntityLedger {
    entity_id: String,
    counterparty_id: String,
    tenant_id: Option<String>,
    trustee_capacity: Option<String>,
    entity_type: String,
    account_code: String,
    is_multi_account: bool,
    accounts: Vec<AccountBalance>,
    opening_balance_cents: i64,
    closing_balance_cents: i64,
    computed_closing_cents: i64,
    rollforward_variance_cents: i64,
    source_fingerprint: String,
    loan_agreement_on_file: bool,
    is_upe_balance: bool,
    movements: Vec<Movement>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchStatus {
    Matched,
    TimingDifference,
    Unmatched,
    AmountMismatch,
    Ambiguous,
    InsufficientEvidence,
    OutOfScope,
}

impl MatchStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Matched => "matched",
            Self::TimingDifference => "timing_difference",
            Self::Unmatched => "unmatched",
            Self::AmountMismatch => "amount_mismatch",
            Self::Ambiguous => "ambiguous",
            Self::InsufficientEvidence => "insufficient_evidence",
            Self::OutOfScope => "out_of_scope",
        }
    }

    fn is_exception(self) -> bool {
        !matches!(self, Self::Matched | Self::TimingDifference)
    }
}

#[derive(Clone, Debug)]
struct MatchItem {
    status: MatchStatus,
    reference: String,
    entity_a_tx_ids: Vec<String>,
    entity_b_tx_ids: Vec<String>,
    entity_a_account_codes: Vec<String>,
    entity_b_account_codes: Vec<String>,
    variance_cents: i64,
    day_difference: Option<u32>,
    reason: String,
}

#[derive(Clone, Debug)]
struct Div7aScreening {
    outcome: &'static str,
    observed_accounting_facts: Vec<String>,
    potential_tax_anomalies: Vec<String>,
    facts_requiring_investigation: Vec<String>,
    legal_notices: Vec<String>,
}

pub struct InterEntityTieoutOutput {
    pub json: Json,
    pub markdown: String,
}

fn to_utf8_str(v: &Json) -> Option<String> {
    match v {
        Json::Str(s) => s.to_utf8(),
        _ => None,
    }
}

fn req_str(obj: &Json, key: &str) -> Result<String> {
    obj.get(key)
        .and_then(to_utf8_str)
        .ok_or_else(|| format!("inter-entity-tieout input missing string '{key}'"))
}

fn req_i64(obj: &Json, key: &str) -> Result<i64> {
    obj.get(key)
        .and_then(Json::as_plain_int)
        .and_then(ToPrimitive::to_i64)
        .ok_or_else(|| format!("inter-entity-tieout input missing i64 integer '{key}'"))
}

fn opt_bool(obj: &Json, key: &str) -> Result<bool> {
    match obj.get(key) {
        None => Ok(false),
        Some(Json::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("field '{key}' must be a boolean")),
    }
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

fn validate_coded_id(value: &str, prefixes: &[&str], field: &str) -> Result<()> {
    let ok = value.split_once('-').is_some_and(|(prefix, rest)| {
        prefixes.contains(&prefix)
            && (1..=32).contains(&rest.len())
            && rest.split('-').all(is_item_id_segment)
            && rest.bytes().any(|b| b.is_ascii_digit())
    }) && !has_digit_run_pii(value);
    if !ok {
        return Err(format!(
            "field '{field}' must use a controlled prefix and coded numeric/period suffix"
        ));
    }
    Ok(())
}

fn validate_currency(value: &str) -> Result<()> {
    if value != "AUD" {
        return Err("v1 supports reporting currency 'AUD' only".into());
    }
    Ok(())
}

fn parse_period_start(doc: &Json, period_end: Date) -> Result<Option<(String, Date)>> {
    match doc.get("period_start_date") {
        None | Some(Json::Null) => Ok(None),
        Some(v) => {
            let s = to_utf8_str(v).ok_or("period_start_date must be an ISO date string or null")?;
            let d =
                isodate::date_fromisoformat(&s).ok_or("invalid ISO date for period_start_date")?;
            if d > period_end {
                return Err("period_start_date must not exceed reporting_period".into());
            }
            Ok(Some((s, d)))
        }
    }
}

fn parse_max_timing_days(doc: &Json) -> Result<u32> {
    match doc.get("max_timing_days") {
        None => Ok(7),
        Some(v) => {
            let n = v
                .as_plain_int()
                .and_then(ToPrimitive::to_i64)
                .ok_or("max_timing_days must be an integer in 0..=31")?;
            if !(0..=31).contains(&n) {
                return Err("max_timing_days must be in 0..=31".into());
            }
            Ok(n as u32)
        }
    }
}

fn parse_snapshot_id(doc: &Json) -> Result<String> {
    match doc.get("statutory_snapshot_id") {
        None | Some(Json::Null) => Ok("none".to_string()),
        Some(v) => {
            let s = to_utf8_str(v).ok_or("statutory_snapshot_id must be a string or null")?;
            let ok = (3..=48).contains(&s.len())
                && s.bytes().all(|b| {
                    b.is_ascii_uppercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_')
                })
                && !has_digit_run_pii(&s);
            if !ok {
                return Err(
                    "statutory_snapshot_id must be 3..=48 uppercase code characters".into(),
                );
            }
            Ok(s)
        }
    }
}

fn parse_ai_declaration(doc: &Json) -> Result<String> {
    match doc.get("ai_involvement_declaration") {
        None => Ok("none_declared".to_string()),
        Some(v) => {
            let s = to_utf8_str(v).ok_or("ai_involvement_declaration must be a string")?;
            if !AI_DECLARATIONS.contains(&s.as_str()) {
                return Err("unsupported ai_involvement_declaration value".into());
            }
            Ok(s)
        }
    }
}

fn parse_evidence(raw: &Json) -> Result<Vec<String>> {
    let arr = match raw.get("evidence") {
        None => return Ok(Vec::new()),
        Some(v) => v
            .as_array()
            .ok_or("movement field 'evidence' must be an array")?,
    };
    let mut out = BTreeSet::new();
    for item in arr {
        let tok = to_utf8_str(item).ok_or("evidence token must be a string")?;
        if !EVIDENCE_TOKENS.contains(&tok.as_str()) {
            return Err("unsupported evidence token".into());
        }
        out.insert(tok);
    }
    if out.contains("none") && out.len() > 1 {
        return Err(
            "evidence array cannot combine 'none' with positive evidence categories".into(),
        );
    }
    Ok(out.into_iter().collect())
}

struct EntityIdentity<'a> {
    entity_id: &'a str,
    counterparty_id: &'a str,
    tenant_id: Option<&'a str>,
    trustee_capacity: Option<&'a str>,
}

fn parse_opt_opaque(raw: &Json, key: &str, prefix: &str) -> Result<Option<String>> {
    match raw.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(v) => {
            let s = to_utf8_str(v).ok_or_else(|| format!("field '{key}' must be a string"))?;
            audit_log::validate_prefixed_opaque(&s, prefix, key)?;
            Ok(Some(s))
        }
    }
}

fn parse_trustee_capacity(raw: &Json, entity_type: &str) -> Result<Option<String>> {
    let Some(v) = raw
        .get("trustee_capacity")
        .filter(|v| !matches!(v, Json::Null))
    else {
        return Ok(None);
    };
    let cap = to_utf8_str(v).ok_or("field 'trustee_capacity' must be a string")?;
    let ok = if entity_type == "trust" {
        TRUST_CAPACITIES.contains(&cap.as_str())
    } else {
        cap == NON_TRUST_CAPACITY
    };
    if !ok {
        return Err("unsupported trustee_capacity for entity_type".into());
    }
    Ok(Some(cap))
}

fn check_opt_field_eq(obj: &Json, key: &str, expected: Option<&str>) -> Result<()> {
    let Some(v) = obj.get(key).filter(|v| !matches!(v, Json::Null)) else {
        return Ok(());
    };
    let actual = to_utf8_str(v).ok_or_else(|| format!("account field '{key}' must be a string"))?;
    if expected != Some(actual.as_str()) {
        return Err(format!(
            "account '{key}' does not match parent entity identity"
        ));
    }
    Ok(())
}

fn sum_i128_to_i64(values: impl Iterator<Item = i64>, label: &str) -> Result<i64> {
    let mut sum: i128 = 0;
    for v in values {
        sum += i128::from(v);
    }
    i64::try_from(sum).map_err(|_| format!("{label} overflowed i64 cents"))
}

fn parse_account_entry(item: &Json, id: &EntityIdentity<'_>) -> Result<AccountBalance> {
    check_allowed_keys(item, ACCOUNT_KEYS, "entity account")?;
    let account_code = req_str(item, "account_code")?;
    validate_account_code(&account_code)?;
    check_opt_field_eq(item, "entity_id", Some(id.entity_id))?;
    check_opt_field_eq(item, "counterparty_id", Some(id.counterparty_id))?;
    check_opt_field_eq(item, "tenant_id", id.tenant_id)?;
    check_opt_field_eq(item, "trustee_capacity", id.trustee_capacity)?;
    let opening_balance_cents = req_i64(item, "opening_balance_cents")?;
    let closing_balance_cents = req_i64(item, "closing_balance_cents")?;
    Ok(AccountBalance {
        account_code,
        opening_balance_cents,
        closing_balance_cents,
        computed_closing_cents: opening_balance_cents,
        rollforward_variance_cents: 0,
        movement_count: 0,
    })
}

fn validate_account_codes_match(raw: &Json, accounts: &[AccountBalance]) -> Result<()> {
    let arr = raw
        .get("account_codes")
        .and_then(Json::as_array)
        .ok_or("entity 'account_codes' must be an array")?;
    let mut declared = BTreeSet::new();
    for item in arr {
        let code = to_utf8_str(item).ok_or("account_codes entry must be a string")?;
        if !declared.insert(code) {
            return Err("duplicate account_code in 'account_codes'".into());
        }
    }
    let expected: BTreeSet<String> = accounts.iter().map(|a| a.account_code.clone()).collect();
    if declared != expected {
        return Err("entity 'account_codes' must exactly match 'accounts' entries".into());
    }
    Ok(())
}

fn parse_multi_accounts(
    raw: &Json,
    id: &EntityIdentity<'_>,
) -> Result<(String, Vec<AccountBalance>, i64, i64)> {
    if raw.get("opening_balance_cents").is_some() || raw.get("closing_balance_cents").is_some() {
        return Err(
            "multi-account entity must declare opening/closing balances in 'accounts', not at entity level"
                .into(),
        );
    }
    let arr = raw
        .get("accounts")
        .and_then(Json::as_array)
        .ok_or("entity 'accounts' must be an array")?;
    if arr.is_empty() {
        return Err("entity 'accounts' list must not be empty".into());
    }
    let mut seen = BTreeSet::new();
    let mut accounts = Vec::with_capacity(arr.len());
    for item in arr {
        let acct = parse_account_entry(item, id)?;
        if !seen.insert(acct.account_code.clone()) {
            return Err("duplicate account_code within entity 'accounts'".into());
        }
        accounts.push(acct);
    }
    accounts.sort_by(|a, b| a.account_code.cmp(&b.account_code));
    let open = sum_i128_to_i64(
        accounts.iter().map(|a| a.opening_balance_cents),
        "aggregated opening balance",
    )?;
    let close = sum_i128_to_i64(
        accounts.iter().map(|a| a.closing_balance_cents),
        "aggregated closing balance",
    )?;
    let display = accounts
        .iter()
        .map(|a| a.account_code.as_str())
        .collect::<Vec<_>>()
        .join(",");
    Ok((display, accounts, open, close))
}

fn parse_entity_accounts(
    raw: &Json,
    id: &EntityIdentity<'_>,
) -> Result<(String, Vec<AccountBalance>, i64, i64, bool)> {
    let has_single = raw.get("account_code").is_some();
    let has_accounts = raw.get("accounts").is_some();
    let has_codes = raw.get("account_codes").is_some();
    if has_single && (has_accounts || has_codes) {
        return Err(
            "entity cannot combine single-account 'account_code' with multi-account declaration"
                .into(),
        );
    }
    if has_codes && !has_accounts {
        return Err("multi-account entity must declare per-account balances in 'accounts'".into());
    }
    if has_accounts {
        let (display, accounts, open, close) = parse_multi_accounts(raw, id)?;
        if has_codes {
            validate_account_codes_match(raw, &accounts)?;
        }
        return Ok((display, accounts, open, close, true));
    }
    let account_code = req_str(raw, "account_code")?;
    validate_account_code(&account_code)?;
    let open = req_i64(raw, "opening_balance_cents")?;
    let close = req_i64(raw, "closing_balance_cents")?;
    let acct = AccountBalance {
        account_code: account_code.clone(),
        opening_balance_cents: open,
        closing_balance_cents: close,
        computed_closing_cents: open,
        rollforward_variance_cents: 0,
        movement_count: 0,
    };
    Ok((account_code, vec![acct], open, close, false))
}

fn resolve_movement_account(
    raw: &Json,
    declared: &BTreeSet<&str>,
    default_code: Option<&str>,
) -> Result<String> {
    let code = match raw.get("account_code") {
        None => default_code
            .ok_or("movement missing 'account_code' for multi-account entity")?
            .to_string(),
        Some(v) => to_utf8_str(v).ok_or("movement 'account_code' must be a string")?,
    };
    if !declared.contains(code.as_str()) {
        return Err("movement 'account_code' is not in entity's declared account set".into());
    }
    Ok(code)
}

fn parse_movement(
    raw: &Json,
    period_end: Date,
    period_start: Option<Date>,
    declared: &BTreeSet<&str>,
    default_code: Option<&str>,
) -> Result<Movement> {
    check_allowed_keys(raw, MOVEMENT_KEYS, "movement")?;
    let tx_id = req_str(raw, "tx_id")?;
    validate_coded_id(&tx_id, TX_PREFIXES, "tx_id")?;
    let account_code = resolve_movement_account(raw, declared, default_code)?;
    let date_str = req_str(raw, "date")?;
    let date = isodate::date_fromisoformat(&date_str).ok_or("invalid ISO date in movement")?;
    if date > period_end {
        return Err("movement date exceeds reporting_period cutoff".into());
    }
    if period_start.is_some_and(|s| date < s) {
        return Err("movement date precedes period_start_date".into());
    }
    let amount_cents = req_i64(raw, "amount_cents")?;
    let reference = req_str(raw, "reference")?;
    if !reference.is_empty() {
        validate_coded_id(&reference, REF_PREFIXES, "reference")?;
    }
    Ok(Movement {
        tx_id,
        account_code,
        date_str,
        date,
        amount_cents,
        reference,
        evidence: parse_evidence(raw)?,
        out_of_scope: opt_bool(raw, "out_of_scope")?,
    })
}

fn parse_movements(
    raw_entity: &Json,
    period_end: Date,
    period_start: Option<Date>,
    accounts: &[AccountBalance],
    is_multi: bool,
) -> Result<(Vec<Movement>, i64)> {
    let arr = raw_entity
        .get("movements")
        .and_then(Json::as_array)
        .ok_or("entity missing 'movements' array")?;
    let declared: BTreeSet<&str> = accounts.iter().map(|a| a.account_code.as_str()).collect();
    let default_code = (!is_multi).then(|| accounts[0].account_code.as_str());
    let mut seen_tx = BTreeSet::new();
    let mut movements = Vec::with_capacity(arr.len());
    for raw in arr {
        let mv = parse_movement(raw, period_end, period_start, &declared, default_code)?;
        if !seen_tx.insert(mv.tx_id.clone()) {
            return Err("duplicate tx_id within entity ledger".into());
        }
        movements.push(mv);
    }
    let sum_cents = sum_i128_to_i64(movements.iter().map(|m| m.amount_cents), "movement sum")?;
    movements.sort_by(|a, b| {
        (
            &a.date_str,
            &a.tx_id,
            &a.account_code,
            a.amount_cents,
            &a.reference,
        )
            .cmp(&(
                &b.date_str,
                &b.tx_id,
                &b.account_code,
                b.amount_cents,
                &b.reference,
            ))
    });
    Ok((movements, sum_cents))
}

fn compute_account_rollforwards(
    accounts: &mut [AccountBalance],
    movements: &[Movement],
) -> Result<()> {
    let mut by_code: BTreeMap<&str, (i128, usize)> = BTreeMap::new();
    for mv in movements {
        let entry = by_code.entry(mv.account_code.as_str()).or_default();
        entry.0 += i128::from(mv.amount_cents);
        entry.1 += 1;
    }
    for acct in accounts {
        let (sum_i128, count) = by_code
            .get(acct.account_code.as_str())
            .copied()
            .unwrap_or((0, 0));
        let move_sum =
            i64::try_from(sum_i128).map_err(|_| "per-account movement sum overflowed i64 cents")?;
        acct.computed_closing_cents = acct
            .opening_balance_cents
            .checked_add(move_sum)
            .ok_or("per-account computed closing balance overflowed i64 cents")?;
        acct.rollforward_variance_cents = acct
            .closing_balance_cents
            .checked_sub(acct.computed_closing_cents)
            .ok_or("per-account rollforward variance overflowed i64 cents")?;
        acct.movement_count = count;
    }
    Ok(())
}

struct ParsedIdentity {
    entity_id: String,
    counterparty_id: String,
    entity_type: String,
    tenant_id: Option<String>,
    trustee_capacity: Option<String>,
}

fn parse_entity_identity(
    raw: &Json,
    expected_period: &str,
    expected_currency: &str,
) -> Result<ParsedIdentity> {
    let entity_id = req_str(raw, "entity_id")?;
    audit_log::validate_prefixed_opaque(&entity_id, "ent_", "entity_id")?;
    let counterparty_id = req_str(raw, "counterparty_id")?;
    audit_log::validate_prefixed_opaque(&counterparty_id, "ent_", "counterparty_id")?;
    let entity_type = req_str(raw, "entity_type")?;
    if !ENTITY_TYPES.contains(&entity_type.as_str()) {
        return Err("unsupported entity_type value".into());
    }
    let tenant_id = parse_opt_opaque(raw, "tenant_id", "org_")?;
    let trustee_capacity = parse_trustee_capacity(raw, &entity_type)?;
    if req_str(raw, "reporting_period")? != expected_period {
        return Err("entity reporting_period does not match top-level reporting_period".into());
    }
    if req_str(raw, "currency")? != expected_currency {
        return Err("multi-currency is out of scope: entity currency does not match".into());
    }
    Ok(ParsedIdentity {
        entity_id,
        counterparty_id,
        entity_type,
        tenant_id,
        trustee_capacity,
    })
}

fn parse_entity(
    raw: &Json,
    expected_period: &str,
    period_end: Date,
    period_start: Option<Date>,
    expected_currency: &str,
) -> Result<EntityLedger> {
    check_allowed_keys(raw, ENTITY_KEYS, "entity")?;
    let pid = parse_entity_identity(raw, expected_period, expected_currency)?;
    let id = EntityIdentity {
        entity_id: &pid.entity_id,
        counterparty_id: &pid.counterparty_id,
        tenant_id: pid.tenant_id.as_deref(),
        trustee_capacity: pid.trustee_capacity.as_deref(),
    };
    let (account_code, mut accounts, open, close, is_multi) = parse_entity_accounts(raw, &id)?;
    let source_fingerprint = req_str(raw, "source_fingerprint")?;
    validate_sha256_hex(&source_fingerprint, "source_fingerprint")?;
    let (movements, movement_sum) =
        parse_movements(raw, period_end, period_start, &accounts, is_multi)?;
    compute_account_rollforwards(&mut accounts, &movements)?;
    let computed = open
        .checked_add(movement_sum)
        .ok_or("computed closing balance overflowed i64 cents")?;
    let variance = close
        .checked_sub(computed)
        .ok_or("rollforward variance overflowed i64 cents")?;
    Ok(EntityLedger {
        entity_id: pid.entity_id,
        counterparty_id: pid.counterparty_id,
        tenant_id: pid.tenant_id,
        trustee_capacity: pid.trustee_capacity,
        entity_type: pid.entity_type,
        account_code,
        is_multi_account: is_multi,
        accounts,
        opening_balance_cents: open,
        closing_balance_cents: close,
        computed_closing_cents: computed,
        rollforward_variance_cents: variance,
        source_fingerprint,
        loan_agreement_on_file: opt_bool(raw, "loan_agreement_on_file")?,
        is_upe_balance: opt_bool(raw, "is_upe_balance")?,
        movements,
    })
}

fn pair_item(
    status: MatchStatus,
    a: &Movement,
    b: &Movement,
    variance_cents: i64,
    day_diff: u32,
    reason: String,
) -> MatchItem {
    MatchItem {
        status,
        reference: a.reference.clone(),
        entity_a_tx_ids: vec![a.tx_id.clone()],
        entity_b_tx_ids: vec![b.tx_id.clone()],
        entity_a_account_codes: vec![a.account_code.clone()],
        entity_b_account_codes: vec![b.account_code.clone()],
        variance_cents,
        day_difference: Some(day_diff),
        reason,
    }
}

fn match_single_pair(a: &Movement, b: &Movement, max_timing_days: u32) -> Result<MatchItem> {
    let variance = a
        .amount_cents
        .checked_add(b.amount_cents)
        .ok_or("pair amount variance overflowed i64 cents")?;
    let day_diff = (isodate::ordinal(a.date) - isodate::ordinal(b.date)).unsigned_abs();
    if variance != 0 {
        return Ok(pair_item(
            MatchStatus::AmountMismatch,
            a,
            b,
            variance,
            day_diff,
            "reciprocal movement amounts do not sum to zero".into(),
        ));
    }
    if day_diff == 0 {
        return Ok(pair_item(
            MatchStatus::Matched,
            a,
            b,
            0,
            0,
            "exact reciprocal amount and same-day posting matched".into(),
        ));
    }
    if day_diff <= max_timing_days {
        let (status, reason) = if a.has_corroboration() && b.has_corroboration() {
            (
                MatchStatus::TimingDifference,
                format!(
                    "caller-declared corroborating evidence within {max_timing_days}-day window (unverified)"
                ),
            )
        } else {
            (
                MatchStatus::InsufficientEvidence,
                "amount and dates fall within timing window but corroborating evidence is missing"
                    .into(),
            )
        };
        return Ok(pair_item(status, a, b, 0, day_diff, reason));
    }
    Ok(pair_item(
        MatchStatus::Unmatched,
        a,
        b,
        0,
        day_diff,
        format!("date gap ({day_diff} days) exceeds max_timing_days ({max_timing_days})"),
    ))
}

fn push_unpaired(
    items: &mut Vec<MatchItem>,
    mv: &Movement,
    is_a: bool,
    status: MatchStatus,
    reason: &str,
) {
    items.push(MatchItem {
        status,
        reference: mv.reference.clone(),
        entity_a_tx_ids: if is_a {
            vec![mv.tx_id.clone()]
        } else {
            Vec::new()
        },
        entity_b_tx_ids: if is_a {
            Vec::new()
        } else {
            vec![mv.tx_id.clone()]
        },
        entity_a_account_codes: if is_a {
            vec![mv.account_code.clone()]
        } else {
            Vec::new()
        },
        entity_b_account_codes: if is_a {
            Vec::new()
        } else {
            vec![mv.account_code.clone()]
        },
        variance_cents: mv.amount_cents,
        day_difference: None,
        reason: reason.into(),
    });
}

fn push_ambiguous_group(
    items: &mut Vec<MatchItem>,
    reference: String,
    as_s: &[&Movement],
    bs_s: &[&Movement],
) -> Result<()> {
    let net = sum_i128_to_i64(
        as_s.iter().chain(bs_s.iter()).map(|m| m.amount_cents),
        "ambiguous group net amount",
    )?;
    items.push(MatchItem {
        status: MatchStatus::Ambiguous,
        reference,
        entity_a_tx_ids: as_s.iter().map(|m| m.tx_id.clone()).collect(),
        entity_b_tx_ids: bs_s.iter().map(|m| m.tx_id.clone()).collect(),
        entity_a_account_codes: as_s.iter().map(|m| m.account_code.clone()).collect(),
        entity_b_account_codes: bs_s.iter().map(|m| m.account_code.clone()).collect(),
        variance_cents: net,
        day_difference: None,
        reason: "multiple candidate movements share the same reference; preserved as ambiguous"
            .into(),
    });
    Ok(())
}

fn bucket_movements<'a>(
    a_moves: &'a [Movement],
    b_moves: &'a [Movement],
    items: &mut Vec<MatchItem>,
) -> BTreeMap<String, (Vec<&'a Movement>, Vec<&'a Movement>)> {
    let mut by_ref: BTreeMap<String, (Vec<&'a Movement>, Vec<&'a Movement>)> = BTreeMap::new();
    for (is_a, list) in [(true, a_moves), (false, b_moves)] {
        for mv in list {
            if mv.out_of_scope {
                push_unpaired(
                    items,
                    mv,
                    is_a,
                    MatchStatus::OutOfScope,
                    "movement flagged out_of_scope for loan tie-out",
                );
            } else if mv.reference.is_empty() && !mv.has_corroboration() {
                push_unpaired(
                    items,
                    mv,
                    is_a,
                    MatchStatus::InsufficientEvidence,
                    "missing reference and corroborating evidence",
                );
            } else if mv.reference.is_empty() {
                push_unpaired(
                    items,
                    mv,
                    is_a,
                    MatchStatus::Unmatched,
                    "movement has no matching reference code",
                );
            } else {
                let entry = by_ref.entry(mv.reference.clone()).or_default();
                if is_a {
                    entry.0.push(mv);
                } else {
                    entry.1.push(mv);
                }
            }
        }
    }
    by_ref
}

fn classify_groups(
    a_moves: &[Movement],
    b_moves: &[Movement],
    max_timing_days: u32,
) -> Result<Vec<MatchItem>> {
    let mut items = Vec::new();
    let by_ref = bucket_movements(a_moves, b_moves, &mut items);
    for (reference, (as_ref, bs_ref)) in by_ref {
        match (as_ref.as_slice(), bs_ref.as_slice()) {
            ([a], [b]) => items.push(match_single_pair(a, b, max_timing_days)?),
            (as_s, []) => {
                for a in as_s {
                    push_unpaired(
                        &mut items,
                        a,
                        true,
                        MatchStatus::Unmatched,
                        "no reciprocal movement in counterparty ledger",
                    );
                }
            }
            ([], bs_s) => {
                for b in bs_s {
                    push_unpaired(
                        &mut items,
                        b,
                        false,
                        MatchStatus::Unmatched,
                        "no reciprocal movement in counterparty ledger",
                    );
                }
            }
            (as_s, bs_s) => push_ambiguous_group(&mut items, reference, as_s, bs_s)?,
        }
    }
    Ok(items)
}

/// In rising order, so the greatest of a company's accounts is the company's.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum LendingExposure {
    None,
    AmbiguousSameDay,
    Definite,
}

/// Each account is screened alone: what a company owes in one account does not
/// repay a loan it made in another.
fn company_lending_exposure(e: &EntityLedger) -> LendingExposure {
    if e.entity_type != "private_company" {
        return LendingExposure::None;
    }
    e.accounts
        .iter()
        .map(|account| account_lending_exposure(account, &e.movements))
        .max()
        .unwrap_or(LendingExposure::None)
}

fn account_lending_exposure(account: &AccountBalance, movements: &[Movement]) -> LendingExposure {
    let mut definite = account.opening_balance_cents > 0 || account.closing_balance_cents > 0;
    let mut ambiguous_same_day = false;
    let mut by_date: BTreeMap<Date, (i128, i128)> = BTreeMap::new();
    for m in movements {
        if m.account_code != account.account_code {
            continue;
        }
        let entry = by_date.entry(m.date).or_default();
        let amt = i128::from(m.amount_cents);
        if amt > 0 {
            entry.0 += amt;
        }
        entry.1 += amt;
    }
    let mut running = i128::from(account.opening_balance_cents);
    for (day_pos, day_net) in by_date.into_values() {
        let day_high = running + day_pos;
        let day_end = running + day_net;
        if day_end > 0 {
            definite = true;
        } else if day_high > 0 {
            ambiguous_same_day = true;
        }
        running = day_end;
    }
    if definite {
        LendingExposure::Definite
    } else if ambiguous_same_day {
        LendingExposure::AmbiguousSameDay
    } else {
        LendingExposure::None
    }
}

/// The balances an exposure was found in, by account where there are several, as
/// their sum can be nil.
fn exposed_balances(e: &EntityLedger) -> String {
    let balances = e.accounts.iter().map(|a| {
        let code = if e.is_multi_account {
            format!("{} ", a.account_code)
        } else {
            String::new()
        };
        format!(
            "{code}opening {}, closing {}",
            format_cents(a.opening_balance_cents),
            format_cents(a.closing_balance_cents)
        )
    });
    balances.collect::<Vec<_>>().join("; ")
}

fn collect_company_exposures<'a>(
    a: &'a EntityLedger,
    b: &'a EntityLedger,
) -> Vec<(&'a EntityLedger, &'a EntityLedger, LendingExposure)> {
    let mut out = Vec::new();
    let ea = company_lending_exposure(a);
    if ea != LendingExposure::None {
        out.push((a, b, ea));
    }
    let eb = company_lending_exposure(b);
    if eb != LendingExposure::None {
        out.push((b, a, eb));
    }
    out
}

fn classify_company_exposures(
    exposures: &[(&EntityLedger, &EntityLedger, LendingExposure)],
    has_evidence_gaps: bool,
    anomalies: &mut Vec<String>,
    investigation: &mut Vec<String>,
) -> &'static str {
    for &(company, borrower, exposure) in exposures {
        let label = if exposure == LendingExposure::AmbiguousSameDay {
            "ambiguous same-day"
        } else {
            "definite"
        };
        anomalies.push(format!(
            "Private company '{}' shows {label} lending exposure ({}) with '{}' ({}).",
            company.entity_id,
            exposed_balances(company),
            borrower.entity_id,
            borrower.entity_type
        ));
    }
    let (co, br, exp) = exposures[0];
    if br.entity_type == "private_company" {
        investigation.push("Assess s 109K company-to-company exception, Subdivision E interposed-entity rules and distributable surplus.".into());
        "statutory_exception_review_required"
    } else if has_evidence_gaps || exp == LendingExposure::AmbiguousSameDay {
        investigation.push("Resolve unmatched, ambiguous or uncorroborated movements before practitioner Division 7A classification.".into());
        "insufficient_evidence_for_classification"
    } else if !co.loan_agreement_on_file {
        investigation.push("Verify whether a complying s 109N written loan agreement exists before lodgment day and assess distributable surplus.".into());
        "loan_documentation_required"
    } else {
        investigation.push("Verify s 109N benchmark interest, maximum term, minimum yearly repayments and distributable surplus.".into());
        "potential_div7a_review_required"
    }
}

fn classify_upe_only(
    a: &EntityLedger,
    b: &EntityLedger,
    anomalies: &mut Vec<String>,
) -> &'static str {
    let note = if a.loan_agreement_on_file || b.loan_agreement_on_file {
        "Unpaid present entitlement (UPE) flagged alongside a caller-declared loan agreement on file (unverified); per Commissioner of Taxation v Bendel [2026] HCA 18 an accounting UPE is not automatically a Division 7A loan, and independent verification of whether a separate lending arrangement exists is required."
    } else {
        "Unpaid present entitlement (UPE) flagged without a separately evidenced loan agreement; per Commissioner of Taxation v Bendel [2026] HCA 18 an accounting UPE is not automatically a Division 7A loan, but Subdivision EA and separate arrangements require practitioner review."
    };
    anomalies.push(note.into());
    if a.entity_type == "private_company" && b.entity_type == "private_company" {
        "statutory_exception_review_required"
    } else {
        "potential_div7a_review_required"
    }
}

fn classify_upe_with_exposures(
    a: &EntityLedger,
    b: &EntityLedger,
    exposures: &[(&EntityLedger, &EntityLedger, LendingExposure)],
    has_evidence_gaps: bool,
    anomalies: &mut Vec<String>,
    investigation: &mut Vec<String>,
) -> &'static str {
    let static_upe_only = !a.loan_agreement_on_file
        && !b.loan_agreement_on_file
        && a.movements.is_empty()
        && b.movements.is_empty()
        && a.opening_balance_cents == a.closing_balance_cents
        && b.opening_balance_cents == b.closing_balance_cents;
    if has_evidence_gaps {
        investigation.push("Resolve reconciliation exceptions, rollforward variances or uncorroborated movements before practitioner Division 7A classification.".into());
    }
    if static_upe_only {
        return classify_upe_only(a, b, anomalies);
    }
    anomalies.push(
        "UPE flagged alongside movements, balance change or a loan agreement; per Commissioner of Taxation v Bendel [2026] HCA 18 an accounting UPE is not automatically a Division 7A loan, and this input cannot distinguish UPE-only from a separate or mixed lending arrangement without practitioner verification."
            .into(),
    );
    for &(company, borrower, exposure) in exposures {
        let kind = if exposure == LendingExposure::AmbiguousSameDay {
            "ambiguous same-day accounting"
        } else {
            "definite accounting"
        };
        anomalies.push(format!(
            "Private company '{}' shows qualified potential lending exposure ({kind}; {}) alongside UPE flag with '{}' ({}); not a Division 7A legal determination.",
            company.entity_id,
            exposed_balances(company),
            borrower.entity_id,
            borrower.entity_type
        ));
    }
    investigation.push("Distinguish UPE balances from separate advances/reversals and assess Bendel [2026] HCA 18, Subdivision EA, s 109K/s 109N and distributable surplus.".into());
    if a.entity_type == "private_company" && b.entity_type == "private_company" {
        "statutory_exception_review_required"
    } else {
        "potential_div7a_review_required"
    }
}

fn entity_fact_line(e: &EntityLedger) -> String {
    format!(
        "Entity '{}' ({}) opening {} / closing {}",
        e.entity_id,
        e.entity_type,
        format_cents(e.opening_balance_cents),
        format_cents(e.closing_balance_cents)
    )
}

fn screen_div7a(a: &EntityLedger, b: &EntityLedger, has_evidence_gaps: bool) -> Div7aScreening {
    let mut facts = vec![entity_fact_line(a), entity_fact_line(b)];
    let (mut anomalies, mut investigation) = (Vec::new(), Vec::new());
    let mut notices = vec![
        "An accounting debit/receivable balance is NOT a Division 7A legal determination.".into(),
        BENDEL_NOTICE.into(),
    ];
    let has_upe = a.is_upe_balance || b.is_upe_balance;
    if has_upe {
        facts.push(
            "At least one entity balance is flagged as an unpaid present entitlement (UPE).".into(),
        );
        investigation.push("Review UPE terms under Bendel [2026] HCA 18, Subdivision EA and separate loan arrangements.".into());
    }
    let exposures = collect_company_exposures(a, b);
    let outcome = if a.entity_type == "unknown" || b.entity_type == "unknown" {
        investigation.push("Establish legal entity types and associate relationships before Division 7A assessment.".into());
        "entity_relationship_unknown"
    } else if exposures.is_empty() {
        if has_upe {
            classify_upe_only(a, b, &mut anomalies)
        } else {
            notices.push(NO_INDICATOR_NOTICE.into());
            "no_screening_indicator_detected"
        }
    } else if has_upe {
        classify_upe_with_exposures(
            a,
            b,
            &exposures,
            has_evidence_gaps,
            &mut anomalies,
            &mut investigation,
        )
    } else {
        classify_company_exposures(
            &exposures,
            has_evidence_gaps,
            &mut anomalies,
            &mut investigation,
        )
    };
    Div7aScreening {
        outcome,
        observed_accounting_facts: facts,
        potential_tax_anomalies: anomalies,
        facts_requiring_investigation: investigation,
        legal_notices: notices,
    }
}

fn movement_to_json(m: &Movement, entity_id: &str, include_account_code: bool) -> Json {
    let mut obj = Json::object([
        ("entity_id", Json::str(entity_id)),
        ("tx_id", Json::str(&m.tx_id)),
        ("date", Json::str(&m.date_str)),
        ("amount_cents", Json::int(m.amount_cents)),
        ("reference", Json::str(&m.reference)),
        (
            "caller_declared_evidence",
            Json::Array(m.evidence.iter().map(|s| Json::str(s)).collect()),
        ),
        (
            "evidence_verification_status",
            Json::str("caller_declared_unverified"),
        ),
        ("out_of_scope", Json::Bool(m.out_of_scope)),
    ]);
    if include_account_code {
        obj.set("account_code", Json::str(&m.account_code));
    }
    obj
}

fn account_to_json(a: &AccountBalance) -> Json {
    Json::object([
        ("account_code", Json::str(&a.account_code)),
        ("opening_balance_cents", Json::int(a.opening_balance_cents)),
        ("closing_balance_cents", Json::int(a.closing_balance_cents)),
        (
            "computed_closing_cents",
            Json::int(a.computed_closing_cents),
        ),
        (
            "rollforward_variance_cents",
            Json::int(a.rollforward_variance_cents),
        ),
        ("movement_count", Json::int(a.movement_count as i64)),
    ])
}

fn entity_to_json(e: &EntityLedger) -> Json {
    let mut obj = Json::object([
        ("entity_id", Json::str(&e.entity_id)),
        ("counterparty_id", Json::str(&e.counterparty_id)),
        ("entity_type", Json::str(&e.entity_type)),
        ("account_code", Json::str(&e.account_code)),
        ("opening_balance_cents", Json::int(e.opening_balance_cents)),
        ("closing_balance_cents", Json::int(e.closing_balance_cents)),
        (
            "computed_closing_cents",
            Json::int(e.computed_closing_cents),
        ),
        (
            "rollforward_variance_cents",
            Json::int(e.rollforward_variance_cents),
        ),
        ("movement_count", Json::int(e.movements.len() as i64)),
        (
            "loan_agreement_on_file",
            Json::Bool(e.loan_agreement_on_file),
        ),
        ("is_upe_balance", Json::Bool(e.is_upe_balance)),
        ("source_fingerprint", Json::str(&e.source_fingerprint)),
    ]);
    if e.is_multi_account {
        let codes = e
            .accounts
            .iter()
            .map(|a| Json::str(&a.account_code))
            .collect();
        obj.set("account_codes", Json::Array(codes));
        obj.set(
            "accounts",
            Json::Array(e.accounts.iter().map(account_to_json).collect()),
        );
    }
    if let Some(tid) = &e.tenant_id {
        obj.set("tenant_id", Json::str(tid));
    }
    if let Some(cap) = &e.trustee_capacity {
        obj.set("trustee_capacity", Json::str(cap));
    }
    obj
}

fn match_to_json(m: &MatchItem, include_account_codes: bool) -> Json {
    let mut obj = Json::object([
        ("status", Json::str(m.status.as_str())),
        ("reference", Json::str(&m.reference)),
        (
            "entity_a_tx_ids",
            Json::Array(m.entity_a_tx_ids.iter().map(|s| Json::str(s)).collect()),
        ),
        (
            "entity_b_tx_ids",
            Json::Array(m.entity_b_tx_ids.iter().map(|s| Json::str(s)).collect()),
        ),
        ("variance_cents", Json::int(m.variance_cents)),
        ("reason", Json::str(&m.reason)),
    ]);
    if include_account_codes {
        let a_codes = m
            .entity_a_account_codes
            .iter()
            .map(|s| Json::str(s))
            .collect();
        let b_codes = m
            .entity_b_account_codes
            .iter()
            .map(|s| Json::str(s))
            .collect();
        obj.set("entity_a_account_codes", Json::Array(a_codes));
        obj.set("entity_b_account_codes", Json::Array(b_codes));
    }
    if let Some(d) = m.day_difference {
        obj.set("day_difference", Json::int(i64::from(d)));
    }
    obj
}

fn div7a_to_json(s: &Div7aScreening) -> Json {
    let strs = |v: &[String]| Json::Array(v.iter().map(|x| Json::str(x)).collect());
    Json::object([
        ("outcome", Json::str(s.outcome)),
        ("practitioner_classification_required", Json::Bool(true)),
        (
            "observed_accounting_facts",
            strs(&s.observed_accounting_facts),
        ),
        ("potential_tax_anomalies", strs(&s.potential_tax_anomalies)),
        (
            "facts_requiring_investigation",
            strs(&s.facts_requiring_investigation),
        ),
        ("legal_notices", strs(&s.legal_notices)),
    ])
}

const SCOPE_LIMITATIONS: &[&str] = &[
    "Bounded v1 scope: 2 entities and 1 reporting currency (AUD) only.",
    "Sign convention: net receivable/asset positive; net payable/liability negative; mirror closing balances sum to zero.",
    "Deferred: multi-currency, triangular intercompany, group consolidation, elimination journals and automatic tax determinations.",
    "Evidence tokens are caller-declared and unverified; independent source verification remains required.",
];

struct SummaryMeta<'a> {
    status: &'a str,
    cfg: &'a RunConfig,
    net_closing_difference_cents: i64,
    exception_count: i64,
    evidence_sha256: &'a str,
}

fn fmt_side_ids(tx_ids: &[String], codes: &[String], show_accounts: bool) -> String {
    if tx_ids.is_empty() {
        "-".to_string()
    } else if show_accounts {
        tx_ids
            .iter()
            .zip(codes)
            .map(|(tx, code)| format!("{tx} [{code}]"))
            .collect::<Vec<_>>()
            .join(", ")
    } else {
        tx_ids.join(",")
    }
}

fn render_matches(md: &mut String, matches: &[MatchItem], show_accounts: bool) {
    let _ = writeln!(md, "## Movement Matching Results\n");
    for m in matches {
        let r = if m.reference.is_empty() {
            "none"
        } else {
            &m.reference
        };
        let a_ids = fmt_side_ids(&m.entity_a_tx_ids, &m.entity_a_account_codes, show_accounts);
        let b_ids = fmt_side_ids(&m.entity_b_tx_ids, &m.entity_b_account_codes, show_accounts);
        let days = m
            .day_difference
            .map_or_else(|| "n/a".to_string(), |d| format!("{d}d"));
        let _ = writeln!(
            md,
            "- `{}` ref `{r}` (A: `{a_ids}`, B: `{b_ids}`, day_diff: `{days}`, variance {}): {}",
            m.status.as_str(),
            format_cents(m.variance_cents),
            m.reason
        );
    }
}

fn render_div7a_and_scope(md: &mut String, div7a: &Div7aScreening) {
    let _ = writeln!(md, "\n## Division 7A Screening Indicator\n");
    let _ = writeln!(
        md,
        "- Screening outcome: `{}` (practitioner classification required)",
        div7a.outcome
    );
    for a in &div7a.potential_tax_anomalies {
        let _ = writeln!(md, "- Potential tax anomaly: {a}");
    }
    for inv in &div7a.facts_requiring_investigation {
        let _ = writeln!(md, "- Investigation required: {inv}");
    }
    for n in &div7a.legal_notices {
        let _ = writeln!(md, "- Notice: {n}");
    }
    let _ = writeln!(md, "\n## Scope Limitations\n");
    for lim in SCOPE_LIMITATIONS {
        let _ = writeln!(md, "- {lim}");
    }
}

fn render_entity_table(
    md: &mut String,
    meta: &SummaryMeta<'_>,
    a: &EntityLedger,
    b: &EntityLedger,
) {
    let _ = writeln!(md, "## Entity Balance Summary\n");
    let _ = writeln!(
        md,
        "| Entity | Type | GL Code | Opening | Closing | Computed | Rollforward Variance |"
    );
    let _ = writeln!(md, "| --- | --- | --- | ---: | ---: | ---: | ---: |");
    for e in [a, b] {
        let _ = writeln!(
            md,
            "| `{}` | `{}` | `{}` | {} | {} | {} | {} |",
            e.entity_id,
            e.entity_type,
            e.account_code,
            format_cents(e.opening_balance_cents),
            format_cents(e.closing_balance_cents),
            format_cents(e.computed_closing_cents),
            format_cents(e.rollforward_variance_cents)
        );
    }
    if a.accounts.len() > 1 || b.accounts.len() > 1 {
        let _ = writeln!(md, "\n### Per-Account Breakdown\n");
        let _ = writeln!(
            md,
            "| Entity | GL Code | Opening | Closing | Computed | Rollforward Variance | Movements |"
        );
        let _ = writeln!(md, "| --- | --- | ---: | ---: | ---: | ---: | ---: |");
        for e in [a, b] {
            for acct in &e.accounts {
                let _ = writeln!(
                    md,
                    "| `{}` | `{}` | {} | {} | {} | {} | {} |",
                    e.entity_id,
                    acct.account_code,
                    format_cents(acct.opening_balance_cents),
                    format_cents(acct.closing_balance_cents),
                    format_cents(acct.computed_closing_cents),
                    format_cents(acct.rollforward_variance_cents),
                    acct.movement_count
                );
            }
        }
    }
    let _ = writeln!(
        md,
        "\n- Net reciprocal closing difference (`A + B`): {} | Exceptions: {}\n",
        format_cents(meta.net_closing_difference_cents),
        meta.exception_count
    );
}

fn render_markdown(
    meta: &SummaryMeta<'_>,
    a: &EntityLedger,
    b: &EntityLedger,
    matches: &[MatchItem],
    div7a: &Div7aScreening,
) -> String {
    let mut md = String::new();
    let _ = writeln!(md, "# Inter-Entity Reciprocal Loan Tie-Out Workpaper\n");
    let _ = writeln!(md, "**Overall status: {}**\n", meta.status);
    let _ = writeln!(md, "{REVIEW_NOTICE}\n");
    let _ = writeln!(md, "## Scope, Integrity and TPB(GS) 55/2026 Governance\n");
    let period_start_label = meta
        .cfg
        .period_start_date
        .as_deref()
        .unwrap_or("none (unbounded lower boundary)");
    let _ = writeln!(
        md,
        "- Reporting period: `{}` | Period start: `{period_start_label}` | Currency: `{}` | Max timing window: `{} days`",
        meta.cfg.reporting_period, meta.cfg.currency, meta.cfg.max_timing_days
    );
    let _ = writeln!(
        md,
        "- Engine: `{}` | Policy: `{MATCHING_POLICY_VERSION}` | Statutory snapshot: `{}` | AI declaration: `{}`",
        env!("CARGO_PKG_VERSION"),
        meta.cfg.statutory_snapshot_id,
        meta.cfg.ai_involvement_declaration
    );
    let _ = writeln!(md, "- Evidence SHA-256: `{}`", meta.evidence_sha256);
    let _ = writeln!(
        md,
        "- Source fingerprints: `{}`=`{}`, `{}`=`{}`",
        a.entity_id, a.source_fingerprint, b.entity_id, b.source_fingerprint
    );
    let _ = writeln!(md, "- Digest scope: {DIGEST_SCOPE_NOTICE}");
    let _ = writeln!(
        md,
        "- Approval envelope: `pending_independent_review` (independent reviewer sign-off required; any change to `evidence_sha256` invalidates approval).\n"
    );
    render_entity_table(&mut md, meta, a, b);
    render_matches(&mut md, matches, a.is_multi_account || b.is_multi_account);
    render_div7a_and_scope(&mut md, div7a);
    md
}

fn count_status(matches: &[MatchItem], target: MatchStatus) -> i64 {
    matches.iter().filter(|m| m.status == target).count() as i64
}

fn build_exceptions_list(
    a: &EntityLedger,
    b: &EntityLedger,
    net_diff: i64,
    matches: &[MatchItem],
) -> Vec<Json> {
    let mut out = Vec::new();
    for e in [a, b] {
        if e.accounts.len() == 1 {
            if e.rollforward_variance_cents != 0 {
                out.push(Json::object([
                    ("kind", Json::str("arithmetic_mismatch")),
                    ("entity_id", Json::str(&e.entity_id)),
                    ("variance_cents", Json::int(e.rollforward_variance_cents)),
                ]));
            }
        } else {
            for acct in &e.accounts {
                if acct.rollforward_variance_cents != 0 {
                    out.push(Json::object([
                        ("kind", Json::str("arithmetic_mismatch")),
                        ("entity_id", Json::str(&e.entity_id)),
                        ("account_code", Json::str(&acct.account_code)),
                        ("variance_cents", Json::int(acct.rollforward_variance_cents)),
                    ]));
                }
            }
        }
    }
    if net_diff != 0 {
        out.push(Json::object([
            ("kind", Json::str("reciprocal_balance_difference")),
            ("variance_cents", Json::int(net_diff)),
        ]));
    }
    let is_multi_tieout = a.is_multi_account || b.is_multi_account;
    for m in matches.iter().filter(|m| m.status.is_exception()) {
        out.push(match_to_json(m, is_multi_tieout));
    }
    out
}

struct RunConfig {
    reporting_period: String,
    period_start_date: Option<String>,
    currency: String,
    max_timing_days: u32,
    statutory_snapshot_id: String,
    ai_involvement_declaration: String,
    input_sha256: String,
}

fn build_reconciliation_summary(
    status: &str,
    net_diff: i64,
    exception_count: usize,
    matches: &[MatchItem],
) -> Json {
    Json::object([
        ("status", Json::str(status)),
        ("net_closing_difference_cents", Json::int(net_diff)),
        ("exception_count", Json::int(exception_count as i64)),
        (
            "matched_count",
            Json::int(count_status(matches, MatchStatus::Matched)),
        ),
        (
            "timing_difference_count",
            Json::int(count_status(matches, MatchStatus::TimingDifference)),
        ),
        (
            "unmatched_count",
            Json::int(count_status(matches, MatchStatus::Unmatched)),
        ),
        (
            "amount_mismatch_count",
            Json::int(count_status(matches, MatchStatus::AmountMismatch)),
        ),
        (
            "ambiguous_count",
            Json::int(count_status(matches, MatchStatus::Ambiguous)),
        ),
        (
            "insufficient_evidence_count",
            Json::int(count_status(matches, MatchStatus::InsufficientEvidence)),
        ),
        (
            "out_of_scope_count",
            Json::int(count_status(matches, MatchStatus::OutOfScope)),
        ),
    ])
}

fn build_exceptions_section(exceptions: Vec<Json>) -> Json {
    Json::object([
        ("exceptions", Json::Array(exceptions)),
        (
            "scope_limitations",
            Json::Array(SCOPE_LIMITATIONS.iter().map(|s| Json::str(s)).collect()),
        ),
    ])
}

fn build_fingerprints_and_txs(cfg: &RunConfig, a: &EntityLedger, b: &EntityLedger) -> (Json, Json) {
    let fps = Json::object([
        ("input_sha256", Json::str(&cfg.input_sha256)),
        (
            "entity_a_source_fingerprint",
            Json::str(&a.source_fingerprint),
        ),
        (
            "entity_b_source_fingerprint",
            Json::str(&b.source_fingerprint),
        ),
    ]);
    let is_multi_tieout = a.is_multi_account || b.is_multi_account;
    let txs: Vec<Json> = a
        .movements
        .iter()
        .map(|m| movement_to_json(m, &a.entity_id, is_multi_tieout))
        .chain(
            b.movements
                .iter()
                .map(|m| movement_to_json(m, &b.entity_id, is_multi_tieout)),
        )
        .collect();
    (fps, Json::Array(txs))
}

fn build_evidence_payload(
    cfg: &RunConfig,
    a: &EntityLedger,
    b: &EntityLedger,
    summary: Json,
    matches: &[MatchItem],
    exceptions: Vec<Json>,
    div7a: &Div7aScreening,
) -> Json {
    let is_multi = a.is_multi_account || b.is_multi_account;
    let (fps, txs) = build_fingerprints_and_txs(cfg, a, b);
    let match_json: Vec<Json> = matches.iter().map(|m| match_to_json(m, is_multi)).collect();
    Json::object([
        ("schema_version", Json::int(1)),
        ("engine_version", Json::str(env!("CARGO_PKG_VERSION"))),
        (
            "matching_policy_version",
            Json::str(MATCHING_POLICY_VERSION),
        ),
        ("max_timing_days", Json::int(i64::from(cfg.max_timing_days))),
        ("reporting_period", Json::str(&cfg.reporting_period)),
        (
            "period_start_date",
            cfg.period_start_date
                .as_deref()
                .map_or(Json::Null, Json::str),
        ),
        ("currency", Json::str(&cfg.currency)),
        (
            "statutory_snapshot_id",
            Json::str(&cfg.statutory_snapshot_id),
        ),
        (
            "ai_involvement_declaration",
            Json::str(&cfg.ai_involvement_declaration),
        ),
        ("input_fingerprints", fps),
        (
            "entity_mappings",
            Json::Array(vec![entity_to_json(a), entity_to_json(b)]),
        ),
        ("transactions", txs),
        ("reconciliation_summary", summary),
        ("match_results", Json::Array(match_json)),
        (
            "exceptions_and_limitations",
            build_exceptions_section(exceptions),
        ),
        ("div7a_screening", div7a_to_json(div7a)),
    ])
}

fn build_output(
    cfg: &RunConfig,
    a: &EntityLedger,
    b: &EntityLedger,
    net_diff: i64,
    matches: &[MatchItem],
    exceptions: Vec<Json>,
) -> InterEntityTieoutOutput {
    let div7a = screen_div7a(a, b, !exceptions.is_empty());
    let status = if exceptions.is_empty() && div7a.outcome == "no_screening_indicator_detected" {
        "PASS"
    } else {
        "REVIEW"
    };
    let exception_count = exceptions.len();
    let summary = build_reconciliation_summary(status, net_diff, exception_count, matches);
    let evidence_payload = build_evidence_payload(cfg, a, b, summary, matches, exceptions, &div7a);
    let evidence_sha256 = crate::sha256(pyjson::dumps(&evidence_payload, true).as_bytes());
    let approval_envelope = Json::object([
        ("preparer_identity", Json::str("unassigned")),
        ("reviewer_identity", Json::str("unassigned")),
        (
            "review_disposition",
            Json::str("pending_independent_review"),
        ),
        ("approval_signature", Json::str("unsigned")),
        ("bound_evidence_sha256", Json::str(&evidence_sha256)),
        (
            "reapproval_rule",
            Json::str(
                "Independent practitioner review is required; any change to evidence_sha256 invalidates prior approval and requires reapproval.",
            ),
        ),
    ]);
    let meta = SummaryMeta {
        status,
        cfg,
        net_closing_difference_cents: net_diff,
        exception_count: exception_count as i64,
        evidence_sha256: &evidence_sha256,
    };
    let markdown = render_markdown(&meta, a, b, matches, &div7a);
    let json = Json::object([
        ("status", Json::str(status)),
        ("review_notice", Json::str(REVIEW_NOTICE)),
        ("evidence_sha256", Json::str(&evidence_sha256)),
        ("digest_scope_notice", Json::str(DIGEST_SCOPE_NOTICE)),
        ("evidence_payload", evidence_payload),
        ("approval_envelope", approval_envelope),
    ]);
    InterEntityTieoutOutput { json, markdown }
}

fn parse_pair_entities(
    doc: &Json,
    cfg: &RunConfig,
    period_end: Date,
    period_start: Option<Date>,
) -> Result<(EntityLedger, EntityLedger)> {
    let entities_arr = doc
        .get("entities")
        .and_then(Json::as_array)
        .ok_or("inter-entity-tieout input missing 'entities' array")?;
    if entities_arr.len() != 2 {
        return Err(format!(
            "v1 requires exactly 2 entities, got {}",
            entities_arr.len()
        ));
    }
    let mut a = parse_entity(
        &entities_arr[0],
        &cfg.reporting_period,
        period_end,
        period_start,
        &cfg.currency,
    )?;
    let mut b = parse_entity(
        &entities_arr[1],
        &cfg.reporting_period,
        period_end,
        period_start,
        &cfg.currency,
    )?;
    if a.entity_id == b.entity_id {
        return Err("entities must have distinct entity_id values".into());
    }
    if a.counterparty_id != b.entity_id || b.counterparty_id != a.entity_id {
        return Err("entities must have explicit reciprocal counterparty_id mappings".into());
    }
    if a.entity_id > b.entity_id {
        std::mem::swap(&mut a, &mut b);
    }
    Ok((a, b))
}

pub fn run_from_str(raw: &str) -> Result<InterEntityTieoutOutput> {
    let doc = pyjson::loads(raw).map_err(|e| format!("invalid inter-entity-tieout JSON: {e:?}"))?;
    check_allowed_keys(&doc, ROOT_KEYS, "inter-entity-tieout input")?;
    let reporting_period = req_str(&doc, "reporting_period")?;
    let period_end = isodate::date_fromisoformat(&reporting_period)
        .ok_or("invalid ISO date for reporting_period")?;
    let period_start_pair = parse_period_start(&doc, period_end)?;
    let period_start = period_start_pair.as_ref().map(|(_, d)| *d);
    let currency = req_str(&doc, "currency")?;
    validate_currency(&currency)?;
    let cfg = RunConfig {
        reporting_period,
        period_start_date: period_start_pair.map(|(s, _)| s),
        currency,
        max_timing_days: parse_max_timing_days(&doc)?,
        statutory_snapshot_id: parse_snapshot_id(&doc)?,
        ai_involvement_declaration: parse_ai_declaration(&doc)?,
        input_sha256: crate::sha256(raw.as_bytes()),
    };
    let (a, b) = parse_pair_entities(&doc, &cfg, period_end, period_start)?;
    let net_diff = a
        .closing_balance_cents
        .checked_add(b.closing_balance_cents)
        .ok_or("reciprocal closing balance sum overflowed i64 cents")?;
    let matches = classify_groups(&a.movements, &b.movements, cfg.max_timing_days)?;
    let exceptions = build_exceptions_list(&a, &b, net_diff, &matches);
    Ok(build_output(&cfg, &a, &b, net_diff, &matches, exceptions))
}

pub fn run_file(
    input_path: &Path,
    out_json: Option<&Path>,
    out_md: Option<&Path>,
) -> Result<InterEntityTieoutOutput> {
    let raw = read_input_no_follow(input_path)?;
    let (json_dest, md_dest) = resolve_output_paths(input_path, out_json, out_md)?;
    let output = run_from_str(&raw)?;
    if let Some(dest) = &json_dest {
        write_atomic(
            dest,
            &(pyjson::pretty(&output.json) + "\n"),
            "inter-entity-tieout JSON workpaper",
        )?;
    }
    if let Some(dest) = &md_dest {
        write_atomic(
            dest,
            &output.markdown,
            "inter-entity-tieout Markdown workpaper",
        )?;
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

    const ENT_A: &str = "ent_000000000000000a";
    const ENT_B: &str = "ent_000000000000000b";

    fn ent(
        id: &str,
        cp: &str,
        etype: &str,
        open: i64,
        close: i64,
        moves: &str,
        extra: &str,
    ) -> String {
        let code = if id == ENT_A { "1-2100" } else { "2-2100" };
        format!(
            r#"{{"entity_id":"{id}","counterparty_id":"{cp}","entity_type":"{etype}","reporting_period":"2026-06-30","account_code":"{code}","currency":"AUD","opening_balance_cents":{open},"closing_balance_cents":{close},"source_fingerprint":"{}","movements":[{moves}]{extra}}}"#,
            fp('a')
        )
    }

    fn pair_doc(a: &str, b: &str, extra: &str) -> String {
        format!(
            r#"{{"reporting_period":"2026-06-30","currency":"AUD"{extra},"entities":[{a},{b}]}}"#
        )
    }

    #[test]
    fn matches_order_independently() {
        let m_a1 = r#"{"tx_id":"TX-001","date":"2026-06-10","amount_cents":50000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#;
        let m_a2 = r#"{"tx_id":"TX-002","date":"2026-06-28","amount_cents":25000,"reference":"REF-002","evidence":["remittance_advice"]}"#;
        let m_b1 = r#"{"tx_id":"TX-011","date":"2026-06-10","amount_cents":-50000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#;
        let m_b2 = r#"{"tx_id":"TX-012","date":"2026-06-30","amount_cents":-25000,"reference":"REF-002","evidence":["remittance_advice"]}"#;
        let ma = format!("{m_a1},{m_a2}");
        let mb = format!("{m_b1},{m_b2}");
        let mar = format!("{m_a2},{m_a1}");
        let mbr = format!("{m_b2},{m_b1}");
        let ea = ent(ENT_A, ENT_B, "trust", 0, 75000, &ma, "");
        let eb = ent(ENT_B, ENT_A, "trust", 0, -75000, &mb, "");
        let ea_r = ent(ENT_A, ENT_B, "trust", 0, 75000, &mar, "");
        let eb_r = ent(ENT_B, ENT_A, "trust", 0, -75000, &mbr, "");
        let opt = r#","statutory_snapshot_id":"AU-2026-06","ai_involvement_declaration":"human_prepared_only""#;
        let out1 = run_from_str(&pair_doc(&ea, &eb, opt)).unwrap();
        let out2 = run_from_str(&pair_doc(&eb_r, &ea_r, opt)).unwrap();
        assert!(out1.json.at("status").is_str("PASS"));
        assert_eq!(
            pyjson::dumps(out1.json.at("evidence_payload").at("match_results"), true),
            pyjson::dumps(out2.json.at("evidence_payload").at("match_results"), true)
        );
    }

    #[test]
    fn net_zero_closing_does_not_conceal_offsetting_unmatched_items() {
        let mv = r#"{"tx_id":"TX-001","date":"2026-06-10","amount_cents":10000,"reference":"REF-001","evidence":["journal_voucher"]},{"tx_id":"TX-002","date":"2026-06-11","amount_cents":-10000,"reference":"REF-002","evidence":["journal_voucher"]}"#;
        let ua = ent(ENT_A, ENT_B, "trust", 0, 0, mv, "");
        let ub = ent(ENT_B, ENT_A, "trust", 0, 0, "", "");
        assert!(
            run_from_str(&pair_doc(&ua, &ub, ""))
                .unwrap()
                .json
                .at("status")
                .is_str("REVIEW")
        );
    }

    #[test]
    fn classifies_all_seven_match_statuses_and_rollforward_mismatch() {
        let a_moves = [
            r#"{"tx_id":"TX-001","date":"2026-06-01","amount_cents":1000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#,
            r#"{"tx_id":"TX-002","date":"2026-06-01","amount_cents":2000,"reference":"REF-002","evidence":["bank_transfer_receipt"]}"#,
            r#"{"tx_id":"TX-003","date":"2026-06-01","amount_cents":3000,"reference":"REF-003","evidence":["none"]}"#,
            r#"{"tx_id":"TX-004","date":"2026-06-01","amount_cents":4000,"reference":"REF-004","evidence":["bank_transfer_receipt"]}"#,
            r#"{"tx_id":"TX-005","date":"2026-06-01","amount_cents":5000,"reference":"REF-005","evidence":["bank_transfer_receipt"]}"#,
            r#"{"tx_id":"TX-006","date":"2026-06-01","amount_cents":6000,"reference":"REF-006","evidence":["bank_transfer_receipt"]}"#,
            r#"{"tx_id":"TX-007","date":"2026-06-01","amount_cents":6000,"reference":"REF-006","evidence":["bank_transfer_receipt"]}"#,
            r#"{"tx_id":"TX-008","date":"2026-06-01","amount_cents":7000,"reference":"","evidence":[]}"#,
            r#"{"tx_id":"TX-009","date":"2026-06-01","amount_cents":8000,"reference":"","evidence":["journal_voucher"]}"#,
            r#"{"tx_id":"TX-010","date":"2026-06-01","amount_cents":9000,"reference":"REF-010","evidence":["board_minute"],"out_of_scope":true}"#,
        ]
        .join(",");
        let b_moves = [
            r#"{"tx_id":"TX-101","date":"2026-06-01","amount_cents":-1000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#,
            r#"{"tx_id":"TX-102","date":"2026-06-03","amount_cents":-2000,"reference":"REF-002","evidence":["remittance_advice"]}"#,
            r#"{"tx_id":"TX-103","date":"2026-06-03","amount_cents":-3000,"reference":"REF-003","evidence":["none"]}"#,
            r#"{"tx_id":"TX-104","date":"2026-06-20","amount_cents":-4000,"reference":"REF-004","evidence":["bank_transfer_receipt"]}"#,
            r#"{"tx_id":"TX-105","date":"2026-06-01","amount_cents":-4500,"reference":"REF-005","evidence":["bank_transfer_receipt"]}"#,
            r#"{"tx_id":"TX-106","date":"2026-06-01","amount_cents":-6000,"reference":"REF-006","evidence":["bank_transfer_receipt"]}"#,
            r#"{"tx_id":"TX-107","date":"2026-06-01","amount_cents":-100,"reference":"REF-099","evidence":["journal_voucher"]}"#,
        ]
        .join(",");
        let ea = ent(ENT_A, ENT_B, "trust", 0, 99999, &a_moves, "");
        let eb = ent(ENT_B, ENT_A, "trust", 0, -20600, &b_moves, "");
        let out = run_from_str(&pair_doc(&ea, &eb, r#","max_timing_days":5"#)).unwrap();
        let sum = out.json.at("evidence_payload").at("reconciliation_summary");
        for key in [
            "matched_count",
            "timing_difference_count",
            "unmatched_count",
            "amount_mismatch_count",
            "ambiguous_count",
            "insufficient_evidence_count",
            "out_of_scope_count",
        ] {
            let n = sum
                .at(key)
                .as_plain_int()
                .and_then(ToPrimitive::to_i64)
                .unwrap();
            assert!(n >= 1, "{key}");
        }
        assert!(out.markdown.contains("out_of_scope"));
    }

    fn assert_div7a(ta: &str, tb: &str, bal: (i64, i64), ext: (&str, &str), want: &str) {
        let ea = ent(ENT_A, ENT_B, ta, bal.0, bal.0, "", ext.0);
        let eb = ent(ENT_B, ENT_A, tb, bal.1, bal.1, "", ext.1);
        let out = run_from_str(&pair_doc(&ea, &eb, "")).unwrap();
        let got = out
            .json
            .at("evidence_payload")
            .at("div7a_screening")
            .at("outcome");
        assert!(got.is_str(want), "want {want}");
    }

    #[test]
    fn screens_all_six_div7a_outcomes_and_bendel_upe_notice() {
        assert_div7a(
            "unknown",
            "trust",
            (1000, -1000),
            ("", ""),
            "entity_relationship_unknown",
        );
        assert_div7a(
            "private_company",
            "private_company",
            (1000, -1000),
            ("", ""),
            "statutory_exception_review_required",
        );
        let no_loan = r#","loan_agreement_on_file":false"#;
        assert_div7a(
            "private_company",
            "trust",
            (1000, -1000),
            (no_loan, ""),
            "loan_documentation_required",
        );
        let loan = r#","loan_agreement_on_file":true"#;
        assert_div7a(
            "trust",
            "private_company",
            (-1000, 1000),
            ("", loan),
            "potential_div7a_review_required",
        );
        assert_div7a(
            "trust",
            "individual_associate",
            (1000, -1000),
            ("", ""),
            "no_screening_indicator_detected",
        );
        let ea = ent(ENT_A, ENT_B, "private_company", 1000, 2000, "", "");
        let eb = ent(ENT_B, ENT_A, "trust", -1000, -1000, "", "");
        let gap = run_from_str(&pair_doc(&ea, &eb, "")).unwrap();
        let got = gap
            .json
            .at("evidence_payload")
            .at("div7a_screening")
            .at("outcome");
        assert!(got.is_str("insufficient_evidence_for_classification"));
    }

    #[test]
    fn rejects_invalid_inputs_and_checked_overflows() {
        let va = ent(ENT_A, ENT_B, "trust", 0, 0, "", "");
        let vb = ent(ENT_B, ENT_A, "trust", 0, 0, "", "");
        let bad_docs = [
            "not json".to_string(),
            r#"{}"#.into(),
            r#"{"reporting_period":"2026-99-99","currency":"AUD","entities":[]}"#.into(),
            r#"{"reporting_period":"2026-06-30","currency":"au","entities":[]}"#.into(),
            r#"{"reporting_period":"2026-06-30","currency":"AUD","max_timing_days":"x","entities":[]}"#.into(),
            r#"{"reporting_period":"2026-06-30","currency":"AUD","max_timing_days":40,"entities":[]}"#.into(),
            r#"{"reporting_period":"2026-06-30","currency":"AUD","statutory_snapshot_id":1,"entities":[]}"#.into(),
            r#"{"reporting_period":"2026-06-30","currency":"AUD","statutory_snapshot_id":"bad!","entities":[]}"#.into(),
            r#"{"reporting_period":"2026-06-30","currency":"AUD","ai_involvement_declaration":1,"entities":[]}"#.into(),
            r#"{"reporting_period":"2026-06-30","currency":"AUD","ai_involvement_declaration":"bad","entities":[]}"#.into(),
            r#"{"reporting_period":"2026-06-30","currency":"AUD"}"#.into(),
            r#"{"reporting_period":"2026-06-30","currency":"AUD","entities":[]}"#.into(),
            pair_doc(&va, &va, ""),
            pair_doc(&va, &ent(ENT_B, "ent_000000000000000c", "trust", 0, 0, "", ""), ""),
            pair_doc(&ent(ENT_A, ENT_B, "bad_type", 0, 0, "", ""), &vb, ""),
            pair_doc(&va.replace("2026-06-30", "2026-03-31"), &vb, ""),
            pair_doc(&va.replace("\"AUD\"", "\"USD\""), &vb, ""),
            pair_doc(&va.replace(&fp('a'), "short"), &vb, ""),
            pair_doc(&ent(ENT_A, ENT_B, "trust", 0, 0, "", r#","loan_agreement_on_file":"yes""#), &vb, ""),
            pair_doc(&ent(ENT_A, ENT_B, "trust", 0, 0, r#"{"tx_id":"bad","date":"2026-06-01","amount_cents":1,"reference":""}"#, ""), &vb, ""),
            pair_doc(&ent(ENT_A, ENT_B, "trust", 0, 0, r#"{"tx_id":"TX-001","date":"2026-06-01","amount_cents":1,"reference":""},{"tx_id":"TX-001","date":"2026-06-01","amount_cents":1,"reference":""}"#, ""), &vb, ""),
            pair_doc(&ent(ENT_A, ENT_B, "trust", 0, 0, r#"{"tx_id":"TX-001","date":"2026-99-99","amount_cents":1,"reference":""}"#, ""), &vb, ""),
            pair_doc(&ent(ENT_A, ENT_B, "trust", 0, 0, r#"{"tx_id":"TX-001","date":"2026-06-01","amount_cents":"bad","reference":""}"#, ""), &vb, ""),
            pair_doc(&ent(ENT_A, ENT_B, "trust", 0, 0, r#"{"tx_id":"TX-001","date":"2026-06-01","amount_cents":1,"reference":"","evidence":"bad"}"#, ""), &vb, ""),
            pair_doc(&ent(ENT_A, ENT_B, "trust", 0, 0, r#"{"tx_id":"TX-001","date":"2026-06-01","amount_cents":1,"reference":"","evidence":["bad_tok"]}"#, ""), &vb, ""),
            pair_doc(&ent(ENT_A, ENT_B, "trust", 0, 0, r#"{"tx_id":"TX-001","date":"2026-06-01","amount_cents":9223372036854775807,"reference":""},{"tx_id":"TX-002","date":"2026-06-01","amount_cents":1,"reference":""}"#, ""), &vb, ""),
            pair_doc(&ent(ENT_A, ENT_B, "trust", 9223372036854775807, 0, r#"{"tx_id":"TX-001","date":"2026-06-01","amount_cents":1,"reference":""}"#, ""), &vb, ""),
            pair_doc(&ent(ENT_A, ENT_B, "trust", 0, 9223372036854775807, r#"{"tx_id":"TX-001","date":"2026-06-01","amount_cents":-1,"reference":""}"#, ""), &vb, ""),
            pair_doc(&ent(ENT_A, ENT_B, "trust", 0, 9223372036854775807, "", ""), &ent(ENT_B, ENT_A, "trust", 0, 1, "", ""), ""),
            pair_doc(&ent(ENT_A, ENT_B, "trust", 0, 0, r#"{"tx_id":"TX-001","date":"2026-06-01","amount_cents":9223372036854775807,"reference":"REF-001"}"#, ""), &ent(ENT_B, ENT_A, "trust", 0, 0, r#"{"tx_id":"TX-002","date":"2026-06-01","amount_cents":1,"reference":"REF-001"}"#, ""), ""),
            pair_doc(&ent(ENT_A, ENT_B, "trust", 0, 0, r#"{"tx_id":"TX-001","date":"2026-06-01","amount_cents":9223372036854775807,"reference":"REF-001"},{"tx_id":"TX-002","date":"2026-06-01","amount_cents":0,"reference":"REF-001"}"#, ""), &ent(ENT_B, ENT_A, "trust", 0, 0, r#"{"tx_id":"TX-003","date":"2026-06-01","amount_cents":1,"reference":"REF-001"}"#, ""), ""),
        ];
        for (i, d) in bad_docs.iter().enumerate() {
            assert!(run_from_str(d).is_err(), "case {i} should fail");
        }
    }

    #[test]
    fn writes_workpapers_via_run_file_and_rejects_bad_paths() {
        let dir = TempDir::new();
        let inp = dir.join("in.json");
        let ea = ent(ENT_A, ENT_B, "trust", 0, 0, "", "");
        let eb = ent(ENT_B, ENT_A, "trust", 0, 0, "", "");
        fs::write(&inp, pair_doc(&ea, &eb, "")).unwrap();
        let out_j = dir.join("workpaper.json");
        let out_m = dir.join("workpaper.md");
        run_file(&inp, Some(&out_j), Some(&out_m)).unwrap();
        run_file(&inp, None, None).unwrap();
        assert!(
            fs::read_to_string(&out_j)
                .unwrap()
                .contains("evidence_sha256")
        );
        assert!(
            fs::read_to_string(&out_m)
                .unwrap()
                .contains(DIGEST_SCOPE_NOTICE)
        );
        assert!(run_file(&inp, Some(&inp), None).is_err());
        assert!(run_file(&dir.join("missing.json"), None, None).is_err());
    }

    #[test]
    fn enforces_period_cutoff_dates() {
        let post_a = r#"{"tx_id":"TX-001","date":"2026-07-15","amount_cents":10000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#;
        let post_b = r#"{"tx_id":"TX-002","date":"2026-07-15","amount_cents":-10000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#;
        let err_post = run_from_str(&pair_doc(
            &ent(ENT_A, ENT_B, "trust", 0, 10000, post_a, ""),
            &ent(ENT_B, ENT_A, "trust", 0, -10000, post_b, ""),
            "",
        ))
        .err()
        .unwrap();
        assert!(err_post.contains("exceeds reporting_period cutoff"));
        let pre_a = r#"{"tx_id":"TX-001","date":"2026-05-31","amount_cents":1000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#;
        let ea_zero = ent(ENT_A, ENT_B, "trust", 0, 0, "", "");
        let eb_zero = ent(ENT_B, ENT_A, "trust", 0, 0, "", "");
        let err_pre = run_from_str(&pair_doc(
            &ent(ENT_A, ENT_B, "trust", 0, 1000, pre_a, ""),
            &eb_zero,
            r#","period_start_date":"2026-06-01""#,
        ))
        .err()
        .unwrap();
        assert!(err_pre.contains("precedes period_start_date"));
        let err_gt = run_from_str(&pair_doc(
            &ea_zero,
            &eb_zero,
            r#","period_start_date":"2026-07-01""#,
        ))
        .err()
        .unwrap();
        assert!(err_gt.contains("period_start_date must not exceed reporting_period"));
        let err_ty = run_from_str(&pair_doc(&ea_zero, &eb_zero, r#","period_start_date":123"#))
            .err()
            .unwrap();
        assert!(err_ty.contains("period_start_date must be an ISO date string or null"));
        let err_iso = run_from_str(&pair_doc(
            &ea_zero,
            &eb_zero,
            r#","period_start_date":"bad""#,
        ))
        .err()
        .unwrap();
        assert!(err_iso.contains("invalid ISO date for period_start_date"));
    }

    #[test]
    fn accepts_inclusive_period_boundaries_and_emits_period_start() {
        let ma = r#"{"tx_id":"TX-001","date":"2026-06-01","amount_cents":1000,"reference":"REF-001","evidence":["bank_transfer_receipt"]},{"tx_id":"TX-002","date":"2026-06-30","amount_cents":2000,"reference":"REF-002","evidence":["bank_transfer_receipt"]}"#;
        let mb = r#"{"tx_id":"TX-011","date":"2026-06-01","amount_cents":-1000,"reference":"REF-001","evidence":["bank_transfer_receipt"]},{"tx_id":"TX-012","date":"2026-06-30","amount_cents":-2000,"reference":"REF-002","evidence":["bank_transfer_receipt"]}"#;
        let out = run_from_str(&pair_doc(
            &ent(ENT_A, ENT_B, "trust", 0, 3000, ma, ""),
            &ent(ENT_B, ENT_A, "trust", 0, -3000, mb, ""),
            r#","period_start_date":"2026-06-01""#,
        ))
        .unwrap();
        assert!(out.json.at("status").is_str("PASS"));
        assert!(
            out.json
                .at("evidence_payload")
                .at("period_start_date")
                .is_str("2026-06-01")
        );
        assert!(out.markdown.contains("Period start: `2026-06-01`"));
    }

    #[test]
    fn accumulates_movements_with_order_independent_i128() {
        let eb_zero = ent(ENT_B, ENT_A, "trust", 0, 0, "", "");
        let p1 = r#"{"tx_id":"TX-001","date":"2026-06-01","amount_cents":9223372036854775807,"reference":""},{"tx_id":"TX-002","date":"2026-06-01","amount_cents":1,"reference":""},{"tx_id":"TX-003","date":"2026-06-01","amount_cents":-1,"reference":""}"#;
        let p2 = r#"{"tx_id":"TX-001","date":"2026-06-01","amount_cents":9223372036854775807,"reference":""},{"tx_id":"TX-003","date":"2026-06-01","amount_cents":-1,"reference":""},{"tx_id":"TX-002","date":"2026-06-01","amount_cents":1,"reference":""}"#;
        let r1 = run_from_str(&pair_doc(
            &ent(ENT_A, ENT_B, "trust", 0, i64::MAX, p1, ""),
            &eb_zero,
            "",
        ))
        .unwrap();
        let r2 = run_from_str(&pair_doc(
            &ent(ENT_A, ENT_B, "trust", 0, i64::MAX, p2, ""),
            &eb_zero,
            "",
        ))
        .unwrap();
        assert_eq!(
            pyjson::dumps(r1.json.at("evidence_payload").at("entity_mappings"), true),
            pyjson::dumps(r2.json.at("evidence_payload").at("entity_mappings"), true)
        );
    }

    #[test]
    fn screens_upe_and_in_period_div7a_exposures() {
        let upe = r#","is_upe_balance":true"#;
        assert_div7a(
            "trust",
            "private_company",
            (0, 0),
            (upe, ""),
            "potential_div7a_review_required",
        );
        assert_div7a(
            "private_company",
            "private_company",
            (0, 0),
            (upe, ""),
            "statutory_exception_review_required",
        );
        let rep_a = r#"{"tx_id":"TX-001","date":"2026-06-01","amount_cents":10000,"reference":"REF-001","evidence":["bank_transfer_receipt"]},{"tx_id":"TX-002","date":"2026-06-15","amount_cents":-10000,"reference":"REF-002","evidence":["bank_transfer_receipt"]}"#;
        let rep_b = r#"{"tx_id":"TX-011","date":"2026-06-01","amount_cents":-10000,"reference":"REF-001","evidence":["bank_transfer_receipt"]},{"tx_id":"TX-012","date":"2026-06-15","amount_cents":10000,"reference":"REF-002","evidence":["bank_transfer_receipt"]}"#;
        let repaid = run_from_str(&pair_doc(
            &ent(ENT_A, ENT_B, "private_company", 0, 0, rep_a, ""),
            &ent(ENT_B, ENT_A, "trust", 0, 0, rep_b, ""),
            "",
        ))
        .unwrap();
        assert!(repaid.json.at("status").is_str("REVIEW"));
        assert!(
            repaid
                .json
                .at("evidence_payload")
                .at("div7a_screening")
                .at("outcome")
                .is_str("loan_documentation_required")
        );
        let rev_a = r#"{"tx_id":"TX-001","date":"2026-06-10","amount_cents":-10000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#;
        let rev_b = r#"{"tx_id":"TX-011","date":"2026-06-10","amount_cents":10000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#;
        let loan = r#","loan_agreement_on_file":true"#;
        let rev = run_from_str(&pair_doc(
            &ent(ENT_A, ENT_B, "private_company", 5000, -5000, rev_a, loan),
            &ent(ENT_B, ENT_A, "trust", -5000, 5000, rev_b, ""),
            "",
        ))
        .unwrap();
        assert!(rev.json.at("status").is_str("REVIEW"));
        assert!(
            rev.json
                .at("evidence_payload")
                .at("div7a_screening")
                .at("outcome")
                .is_str("potential_div7a_review_required")
        );
    }

    #[test]
    fn verifies_determinism_digest_and_markdown_completeness() {
        let ma = r#"{"tx_id":"TX-001","date":"2026-06-10","amount_cents":5000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#;
        let mb = r#"{"tx_id":"TX-002","date":"2026-06-12","amount_cents":-5000,"reference":"REF-001","evidence":["remittance_advice"]}"#;
        let opt = r#","statutory_snapshot_id":"AU-2026-06","ai_involvement_declaration":"human_prepared_only""#;
        let doc1 = pair_doc(
            &ent(ENT_A, ENT_B, "private_company", 0, 5000, ma, ""),
            &ent(ENT_B, ENT_A, "trust", 0, -5000, mb, ""),
            opt,
        );
        let o1 = run_from_str(&doc1).unwrap();
        let o2 = run_from_str(&doc1).unwrap();
        let d1 = to_utf8_str(o1.json.at("evidence_sha256")).unwrap();
        assert_eq!(d1, to_utf8_str(o2.json.at("evidence_sha256")).unwrap());
        assert_eq!(
            d1,
            crate::sha256(pyjson::dumps(o1.json.at("evidence_payload"), true).as_bytes())
        );
        let mut edited = o1.json.clone();
        edited.set(
            "approval_envelope",
            Json::object([("reviewer_identity", Json::str("rev_1"))]),
        );
        assert_eq!(
            crate::sha256(pyjson::dumps(edited.at("evidence_payload"), true).as_bytes()),
            d1
        );
        assert_ne!(
            d1,
            to_utf8_str(
                run_from_str(&doc1.replace("5000", "6000"))
                    .unwrap()
                    .json
                    .at("evidence_sha256")
            )
            .unwrap()
        );
        assert_eq!(
            o1.json
                .at("evidence_payload")
                .at("transactions")
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_markdown_fields(&o1.markdown);
    }

    fn assert_markdown_fields(md: &str) {
        for needle in [
            "TX-001",
            "TX-002",
            "2d",
            "AU-2026-06",
            "human_prepared_only",
            MATCHING_POLICY_VERSION,
            "Potential tax anomaly:",
            "Investigation required:",
            "Scope Limitations",
        ] {
            assert!(md.contains(needle), "missing {needle}");
        }
    }

    #[test]
    fn rejects_contradictory_evidence_and_redacts_diagnostics() {
        let mv = r#"{"tx_id":"TX-001","date":"2026-06-01","amount_cents":0,"reference":"","evidence":["none","bank_transfer_receipt"]}"#;
        let contra = pair_doc(
            &ent(ENT_A, ENT_B, "trust", 0, 0, mv, ""),
            &ent(ENT_B, ENT_A, "trust", 0, 0, "", ""),
            "",
        );
        assert!(run_from_str(&contra).is_err());
        let bad_cur = run_from_str(
            r#"{"reporting_period":"2026-06-30","currency":"SECRET_USD","entities":[]}"#,
        )
        .err()
        .unwrap();
        assert!(!bad_cur.contains("SECRET_USD"));
    }

    #[test]
    fn distinguishes_liability_repayment_from_company_lending() {
        let rep_c = r#"{"tx_id":"TX-001","date":"2026-06-10","amount_cents":4000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#;
        let rep_i = r#"{"tx_id":"TX-002","date":"2026-06-10","amount_cents":-4000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#;
        let liab = run_from_str(&pair_doc(
            &ent(ENT_A, ENT_B, "private_company", -10000, -6000, rep_c, ""),
            &ent(ENT_B, ENT_A, "individual_associate", 10000, 6000, rep_i, ""),
            "",
        ))
        .unwrap();
        assert!(liab.json.at("status").is_str("PASS"));
        assert!(
            liab.json
                .at("evidence_payload")
                .at("div7a_screening")
                .at("outcome")
                .is_str("no_screening_indicator_detected")
        );
        let tmp_c = r#"{"tx_id":"TX-001","date":"2026-06-10","amount_cents":15000,"reference":"REF-001","evidence":["bank_transfer_receipt"]},{"tx_id":"TX-002","date":"2026-06-11","amount_cents":-8000,"reference":"REF-002","evidence":["bank_transfer_receipt"]}"#;
        let tmp_i = r#"{"tx_id":"TX-011","date":"2026-06-10","amount_cents":-15000,"reference":"REF-001","evidence":["bank_transfer_receipt"]},{"tx_id":"TX-012","date":"2026-06-11","amount_cents":8000,"reference":"REF-002","evidence":["bank_transfer_receipt"]}"#;
        let temp_rec = run_from_str(&pair_doc(
            &ent(ENT_A, ENT_B, "private_company", -10000, -3000, tmp_c, ""),
            &ent(ENT_B, ENT_A, "individual_associate", 10000, 3000, tmp_i, ""),
            "",
        ))
        .unwrap();
        assert!(temp_rec.json.at("status").is_str("REVIEW"));
        assert!(
            temp_rec
                .json
                .at("evidence_payload")
                .at("div7a_screening")
                .at("outcome")
                .is_str("loan_documentation_required")
        );
        let amb_c = r#"{"tx_id":"TX-001","date":"2026-06-10","amount_cents":15000,"reference":"REF-001","evidence":["bank_transfer_receipt"]},{"tx_id":"TX-002","date":"2026-06-10","amount_cents":-12000,"reference":"REF-002","evidence":["bank_transfer_receipt"]}"#;
        let amb_i = r#"{"tx_id":"TX-011","date":"2026-06-10","amount_cents":-15000,"reference":"REF-001","evidence":["bank_transfer_receipt"]},{"tx_id":"TX-012","date":"2026-06-10","amount_cents":12000,"reference":"REF-002","evidence":["bank_transfer_receipt"]}"#;
        let amb = run_from_str(&pair_doc(
            &ent(ENT_A, ENT_B, "private_company", -10000, -7000, amb_c, ""),
            &ent(ENT_B, ENT_A, "individual_associate", 10000, 7000, amb_i, ""),
            "",
        ))
        .unwrap();
        assert!(amb.json.at("status").is_str("REVIEW"));
        assert!(
            amb.json
                .at("evidence_payload")
                .at("div7a_screening")
                .at("outcome")
                .is_str("insufficient_evidence_for_classification")
        );
    }

    #[test]
    fn separates_upe_from_definite_lending_and_evaluates_both_companies() {
        let upe_out = run_from_str(&pair_doc(
            &ent(
                ENT_A,
                ENT_B,
                "private_company",
                1000,
                1000,
                "",
                r#","is_upe_balance":true"#,
            ),
            &ent(ENT_B, ENT_A, "trust", -1000, -1000, "", ""),
            "",
        ))
        .unwrap();
        assert!(
            upe_out
                .json
                .at("evidence_payload")
                .at("div7a_screening")
                .at("outcome")
                .is_str("potential_div7a_review_required")
        );
        assert!(!upe_out.markdown.contains("definite lending exposure"));
        assert!(upe_out.markdown.contains("Bendel [2026] HCA 18"));
        let ma = r#"{"tx_id":"TX-001","date":"2026-06-15","amount_cents":-15000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#;
        let mb = r#"{"tx_id":"TX-002","date":"2026-06-15","amount_cents":15000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#;
        let both = run_from_str(&pair_doc(
            &ent(ENT_A, ENT_B, "private_company", 10000, -5000, ma, ""),
            &ent(ENT_B, ENT_A, "private_company", -10000, 5000, mb, ""),
            "",
        ))
        .unwrap();
        let d7 = both.json.at("evidence_payload").at("div7a_screening");
        assert!(
            d7.at("outcome")
                .is_str("statutory_exception_review_required")
        );
        let anom = d7.at("potential_tax_anomalies").as_array().unwrap();
        assert_eq!(anom.len(), 2);
        let s0 = to_utf8_str(&anom[0]).unwrap();
        let s1 = to_utf8_str(&anom[1]).unwrap();
        assert!(s0.contains(ENT_A) && s0.contains("definite lending exposure"));
        assert!(s1.contains(ENT_B) && s1.contains("definite lending exposure"));
    }

    #[test]
    fn guards_upe_payable_with_loan_agreement_against_false_pass() {
        let c1 = run_from_str(&pair_doc(
            &ent(
                ENT_A,
                ENT_B,
                "private_company",
                -1000,
                -1000,
                "",
                r#","loan_agreement_on_file":true"#,
            ),
            &ent(
                ENT_B,
                ENT_A,
                "trust",
                1000,
                1000,
                "",
                r#","is_upe_balance":true"#,
            ),
            "",
        ))
        .unwrap();
        assert!(c1.json.at("status").is_str("REVIEW"));
        assert!(
            c1.json
                .at("evidence_payload")
                .at("div7a_screening")
                .at("outcome")
                .is_str("potential_div7a_review_required")
        );
        assert!(
            c1.markdown
                .contains("caller-declared loan agreement on file (unverified)")
        );
        assert!(
            !c1.markdown
                .contains("without a separately evidenced loan agreement")
        );
    }

    #[test]
    fn preserves_upe_exposure_on_balance_change_same_day_and_company_reversal() {
        // B2 + S3: opening=0, closing=5000, empty movements, UPE flagged -> must NOT take static shortcut, must include evidence-gap prompt.
        let b2 = run_from_str(&pair_doc(
            &ent(
                ENT_A,
                ENT_B,
                "private_company",
                0,
                5000,
                "",
                r#","is_upe_balance":true"#,
            ),
            &ent(ENT_B, ENT_A, "trust", 0, -5000, "", ""),
            "",
        ))
        .unwrap();
        assert!(b2.markdown.contains("definite accounting"));
        assert!(
            b2.markdown
                .contains("Resolve reconciliation exceptions, rollforward variances")
        );
        // S1: ambiguous same-day exposure alongside UPE flag.
        let amb_c = r#"{"tx_id":"TX-001","date":"2026-06-10","amount_cents":15000,"reference":"REF-001","evidence":["bank_transfer_receipt"]},{"tx_id":"TX-002","date":"2026-06-10","amount_cents":-12000,"reference":"REF-002","evidence":["bank_transfer_receipt"]}"#;
        let amb_t = r#"{"tx_id":"TX-011","date":"2026-06-10","amount_cents":-15000,"reference":"REF-001","evidence":["bank_transfer_receipt"]},{"tx_id":"TX-012","date":"2026-06-10","amount_cents":12000,"reference":"REF-002","evidence":["bank_transfer_receipt"]}"#;
        let s1 = run_from_str(&pair_doc(
            &ent(
                ENT_A,
                ENT_B,
                "private_company",
                -10000,
                -7000,
                amb_c,
                r#","is_upe_balance":true"#,
            ),
            &ent(ENT_B, ENT_A, "trust", 10000, 7000, amb_t, ""),
            "",
        ))
        .unwrap();
        assert!(s1.markdown.contains("ambiguous same-day accounting"));
    }

    #[test]
    fn preserves_both_company_exposures_in_mixed_upe_reversal() {
        let ma = r#"{"tx_id":"TX-001","date":"2026-06-15","amount_cents":-15000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#;
        let mb = r#"{"tx_id":"TX-002","date":"2026-06-15","amount_cents":15000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#;
        let s2 = run_from_str(&pair_doc(
            &ent(
                ENT_A,
                ENT_B,
                "private_company",
                10000,
                -5000,
                ma,
                r#","is_upe_balance":true"#,
            ),
            &ent(ENT_B, ENT_A, "private_company", -10000, 5000, mb, ""),
            "",
        ))
        .unwrap();
        let d7 = s2.json.at("evidence_payload").at("div7a_screening");
        assert!(
            d7.at("outcome")
                .is_str("statutory_exception_review_required")
        );
        let anoms: Vec<String> = d7
            .at("potential_tax_anomalies")
            .as_array()
            .unwrap()
            .iter()
            .filter_map(to_utf8_str)
            .collect();
        assert!(anoms.iter().any(|s| s.starts_with(&format!(
            "Private company '{ENT_A}' shows qualified potential lending exposure"
        ))));
        assert!(anoms.iter().any(|s| s.starts_with(&format!(
            "Private company '{ENT_B}' shows qualified potential lending exposure"
        ))));
        // S3: static UPE with reciprocal balance mismatch (has_evidence_gaps == true) still emits evidence-gap prompt.
    }

    #[test]
    fn emits_evidence_gap_prompt_on_static_upe_mismatch() {
        let s3 = run_from_str(&pair_doc(
            &ent(
                ENT_A,
                ENT_B,
                "private_company",
                5000,
                5000,
                "",
                r#","is_upe_balance":true"#,
            ),
            &ent(ENT_B, ENT_A, "trust", -4000, -4000, "", ""),
            "",
        ))
        .unwrap();
        assert!(
            s3.markdown
                .contains("Resolve reconciliation exceptions, rollforward variances")
        );
    }

    #[test]
    fn retains_qualified_lending_exposure_when_upe_has_in_period_movements() {
        let ma = r#"{"tx_id":"TX-001","date":"2026-06-15","amount_cents":5000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#;
        let mb = r#"{"tx_id":"TX-002","date":"2026-06-15","amount_cents":-5000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#;
        let c2 = run_from_str(&pair_doc(
            &ent(
                ENT_A,
                ENT_B,
                "private_company",
                0,
                5000,
                ma,
                r#","is_upe_balance":true"#,
            ),
            &ent(ENT_B, ENT_A, "trust", 0, -5000, mb, ""),
            "",
        ))
        .unwrap();
        assert!(c2.json.at("status").is_str("REVIEW"));
        assert!(
            c2.json
                .at("evidence_payload")
                .at("div7a_screening")
                .at("outcome")
                .is_str("potential_div7a_review_required")
        );
        assert!(c2.markdown.contains("qualified potential lending exposure"));
        assert!(c2.markdown.contains("Bendel [2026] HCA 18"));
        let c2b = run_from_str(&pair_doc(
            &ent(
                ENT_A,
                ENT_B,
                "private_company",
                0,
                5000,
                ma,
                r#","is_upe_balance":true"#,
            ),
            &ent(ENT_B, ENT_A, "private_company", 0, -5000, mb, ""),
            "",
        ))
        .unwrap();
        assert!(
            c2b.json
                .at("evidence_payload")
                .at("div7a_screening")
                .at("outcome")
                .is_str("statutory_exception_review_required")
        );
    }

    fn multi_ent(
        id: &str,
        cp: &str,
        etype: &str,
        accounts: &str,
        moves: &str,
        extra: &str,
    ) -> String {
        format!(
            r#"{{"entity_id":"{id}","counterparty_id":"{cp}","entity_type":"{etype}","reporting_period":"2026-06-30","currency":"AUD","accounts":[{accounts}],"source_fingerprint":"{}","movements":[{moves}]{extra}}}"#,
            fp('b')
        )
    }

    #[test]
    fn multi_account_trust_vs_company_tieout_and_provenance() {
        let co_moves = concat!(
            r#"{"tx_id":"TX-001","account_code":"1-2100","date":"2026-06-10","amount_cents":20000,"reference":"REF-001","evidence":["bank_transfer_receipt"]},"#,
            r#"{"tx_id":"TX-002","date":"2026-06-12","amount_cents":30000,"reference":"REF-002","evidence":["bank_transfer_receipt"]}"#
        );
        let co = ent(
            ENT_A,
            ENT_B,
            "private_company",
            100000,
            150000,
            co_moves,
            r#","tenant_id":"org_000000000000000a","trustee_capacity":"own_capacity","loan_agreement_on_file":true"#,
        );
        let trust_accts = concat!(
            r#"{"account_code":"503-004","opening_balance_cents":0,"closing_balance_cents":-30000,"tenant_id":"org_000000000000000b","entity_id":"ent_000000000000000b","counterparty_id":"ent_000000000000000a","trustee_capacity":"corporate_trustee"},"#,
            r#"{"account_code":"501-004","opening_balance_cents":-100000,"closing_balance_cents":-120000}"#
        );
        let trust_moves = concat!(
            r#"{"tx_id":"TX-101","account_code":"501-004","date":"2026-06-10","amount_cents":-20000,"reference":"REF-001","evidence":["bank_transfer_receipt"]},"#,
            r#"{"tx_id":"TX-102","account_code":"503-004","date":"2026-06-14","amount_cents":-30000,"reference":"REF-002","evidence":["bank_transfer_receipt"]}"#
        );
        let trust = multi_ent(
            ENT_B,
            ENT_A,
            "trust",
            trust_accts,
            trust_moves,
            r#","account_codes":["501-004","503-004"],"tenant_id":"org_000000000000000b","trustee_capacity":"corporate_trustee""#,
        );
        let out = run_from_str(&pair_doc(&co, &trust, "")).unwrap();
        let payload = out.json.at("evidence_payload");
        let summary = payload.at("reconciliation_summary");
        assert_eq!(req_i64(summary, "net_closing_difference_cents").unwrap(), 0);
        assert_eq!(req_i64(summary, "matched_count").unwrap(), 1);
        assert_eq!(req_i64(summary, "timing_difference_count").unwrap(), 1);
        assert_eq!(req_i64(summary, "exception_count").unwrap(), 0);
        let trust_map = &payload.at("entity_mappings").as_array().unwrap()[1];
        assert!(trust_map.at("account_code").is_str("501-004,503-004"));
        assert!(trust_map.at("tenant_id").is_str("org_000000000000000b"));
        assert!(trust_map.at("trustee_capacity").is_str("corporate_trustee"));
        assert_eq!(trust_map.at("accounts").as_array().unwrap().len(), 2);
        assert!(out.markdown.contains("### Per-Account Breakdown"));
        assert!(out.markdown.contains("501-004"));
        assert!(out.markdown.contains("503-004"));
    }

    #[test]
    fn multi_account_catches_offsetting_rollforward_unmatched_and_ambiguous() {
        let co = ent(
            ENT_A,
            ENT_B,
            "trust",
            0,
            10000,
            r#"{"tx_id":"TX-001","date":"2026-06-10","amount_cents":10000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#,
            "",
        );
        // Sub-accounts have +500 / -500 offsetting rollforward variances (net 0) plus unmatched & ambiguous
        let trust_accts = concat!(
            r#"{"account_code":"501-004","opening_balance_cents":0,"closing_balance_cents":-4500},"#,
            r#"{"account_code":"503-004","opening_balance_cents":0,"closing_balance_cents":-7500}"#
        );
        let trust_moves = concat!(
            r#"{"tx_id":"TX-101","account_code":"501-004","date":"2026-06-10","amount_cents":-5000,"reference":"REF-001","evidence":["bank_transfer_receipt"]},"#,
            r#"{"tx_id":"TX-102","account_code":"503-004","date":"2026-06-10","amount_cents":-5000,"reference":"REF-001","evidence":["bank_transfer_receipt"]},"#,
            r#"{"tx_id":"TX-103","account_code":"503-004","date":"2026-06-12","amount_cents":-2000,"reference":"REF-009","evidence":["journal_voucher"]}"#
        );
        let trust = multi_ent(ENT_B, ENT_A, "trust", trust_accts, trust_moves, "");
        let out = run_from_str(&pair_doc(&co, &trust, "")).unwrap();
        let excs = out
            .json
            .at("evidence_payload")
            .at("exceptions_and_limitations")
            .at("exceptions")
            .as_array()
            .unwrap();
        let arith_count = excs
            .iter()
            .filter(|e| {
                e.get("kind")
                    .is_some_and(|v| v.is_str("arithmetic_mismatch"))
            })
            .count();
        assert_eq!(arith_count, 2);
        let summary = out.json.at("evidence_payload").at("reconciliation_summary");
        assert_eq!(req_i64(summary, "ambiguous_count").unwrap(), 1);
        assert_eq!(req_i64(summary, "unmatched_count").unwrap(), 1);
    }

    const LEGACY_ENT_KEYS: &[&str] = &[
        "entity_id",
        "counterparty_id",
        "entity_type",
        "account_code",
        "opening_balance_cents",
        "closing_balance_cents",
        "computed_closing_cents",
        "rollforward_variance_cents",
        "movement_count",
        "loan_agreement_on_file",
        "is_upe_balance",
        "source_fingerprint",
    ];
    const LEGACY_TX_KEYS: &[&str] = &[
        "entity_id",
        "tx_id",
        "date",
        "amount_cents",
        "reference",
        "caller_declared_evidence",
        "evidence_verification_status",
        "out_of_scope",
    ];
    const LEGACY_MATCH_KEYS: &[&str] = &[
        "status",
        "reference",
        "entity_a_tx_ids",
        "entity_b_tx_ids",
        "variance_cents",
        "reason",
        "day_difference",
    ];

    #[test]
    fn preserves_legacy_single_account_schema_and_markdown() {
        let m_a = r#"{"tx_id":"TX-001","date":"2026-06-10","amount_cents":5000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#;
        let m_b = r#"{"tx_id":"TX-002","date":"2026-06-10","amount_cents":-5000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#;
        let ea = ent(ENT_A, ENT_B, "trust", 0, 5000, m_a, "");
        let eb = ent(ENT_B, ENT_A, "trust", 0, -5000, m_b, "");
        let out = run_from_str(&pair_doc(&ea, &eb, "")).unwrap();
        assert!(out.json.at("status").is_str("PASS"));
        assert!(!out.markdown.contains("### Per-Account Breakdown"));
        assert!(out.markdown.contains("(A: `TX-001`, B: `TX-002`,"));
        let payload = out.json.at("evidence_payload");
        for m in payload.at("entity_mappings").as_array().unwrap() {
            assert!(m.has_exact_keys(LEGACY_ENT_KEYS));
        }
        for tx in payload.at("transactions").as_array().unwrap() {
            assert!(tx.has_exact_keys(LEGACY_TX_KEYS));
        }
        assert!(
            payload.at("match_results").as_array().unwrap()[0].has_exact_keys(LEGACY_MATCH_KEYS)
        );
        assert_eq!(MatchStatus::Matched.as_str(), "matched");
    }

    #[test]
    fn offsetting_per_account_rollforward_variances_alone_prevent_pass() {
        let co = ent(
            ENT_A,
            ENT_B,
            "trust",
            0,
            10000,
            r#"{"tx_id":"TX-001","date":"2026-06-10","amount_cents":10000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#,
            "",
        );
        let trust_accts = concat!(
            r#"{"account_code":"501-004","opening_balance_cents":0,"closing_balance_cents":-9900},"#,
            r#"{"account_code":"503-004","opening_balance_cents":0,"closing_balance_cents":-100}"#
        );
        let trust_moves = r#"{"tx_id":"TX-101","account_code":"501-004","date":"2026-06-10","amount_cents":-10000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#;
        let trust = multi_ent(ENT_B, ENT_A, "trust", trust_accts, trust_moves, "");
        let out = run_from_str(&pair_doc(&co, &trust, "")).unwrap();
        assert!(out.json.at("status").is_str("REVIEW"));
        let payload = out.json.at("evidence_payload");
        let summary = payload.at("reconciliation_summary");
        assert_eq!(req_i64(summary, "net_closing_difference_cents").unwrap(), 0);
        assert_eq!(req_i64(summary, "matched_count").unwrap(), 1);
        assert_eq!(req_i64(summary, "exception_count").unwrap(), 2);
        let trust_map = &payload.at("entity_mappings").as_array().unwrap()[1];
        assert_eq!(req_i64(trust_map, "rollforward_variance_cents").unwrap(), 0);
        let excs = payload
            .at("exceptions_and_limitations")
            .at("exceptions")
            .as_array()
            .unwrap();
        assert_eq!(excs.len(), 2);
        assert!(excs[0].at("account_code").is_str("501-004"));
        assert_eq!(req_i64(&excs[0], "variance_cents").unwrap(), 100);
        assert!(excs[1].at("account_code").is_str("503-004"));
        assert_eq!(req_i64(&excs[1], "variance_cents").unwrap(), -100);
    }

    fn order_independent_case(rev: bool) -> Json {
        let a = [
            r#"{"account_code":"501-004","opening_balance_cents":-10000,"closing_balance_cents":-12000}"#,
            r#"{"account_code":"503-004","opening_balance_cents":-5000,"closing_balance_cents":-8000}"#,
        ];
        let m = [
            r#"{"tx_id":"TX-101","account_code":"501-004","date":"2026-06-10","amount_cents":-2000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#,
            r#"{"tx_id":"TX-102","account_code":"503-004","date":"2026-06-12","amount_cents":-3000,"reference":"REF-002","evidence":["bank_transfer_receipt"]}"#,
        ];
        let c = [
            r#"{"tx_id":"TX-001","date":"2026-06-10","amount_cents":2000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#,
            r#"{"tx_id":"TX-002","date":"2026-06-12","amount_cents":3000,"reference":"REF-002","evidence":["bank_transfer_receipt"]}"#,
        ];
        let (i, j) = if rev { (1, 0) } else { (0, 1) };
        let (c_mv, a_ls, m_ls) = (
            format!("{},{}", c[i], c[j]),
            format!("{},{}", a[i], a[j]),
            format!("{},{}", m[i], m[j]),
        );
        let ea = ent(ENT_A, ENT_B, "trust", 15000, 20000, &c_mv, "");
        let codes = if rev {
            r#","account_codes":["503-004","501-004"]"#
        } else {
            r#","account_codes":["501-004","503-004"]"#
        };
        let eb = multi_ent(ENT_B, ENT_A, "trust", &a_ls, &m_ls, codes);
        let doc = if rev {
            pair_doc(&eb, &ea, "")
        } else {
            pair_doc(&ea, &eb, "")
        };
        run_from_str(&doc).unwrap().json
    }

    #[test]
    fn multi_account_aggregation_is_order_independent() {
        let (p1, p2) = (order_independent_case(false), order_independent_case(true));
        for key in [
            "entity_mappings",
            "transactions",
            "reconciliation_summary",
            "match_results",
            "exceptions_and_limitations",
            "div7a_screening",
        ] {
            assert_eq!(
                pyjson::dumps(p1.at("evidence_payload").at(key), true),
                pyjson::dumps(p2.at("evidence_payload").at(key), true),
                "mismatch on {key}"
            );
        }
    }

    #[test]
    fn preserves_explicit_tx_account_pairing_in_ambiguous_matches() {
        let co = ent(
            ENT_A,
            ENT_B,
            "trust",
            0,
            9000,
            r#"{"tx_id":"TX-001","date":"2026-06-10","amount_cents":9000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#,
            "",
        );
        let trust_accts = concat!(
            r#"{"account_code":"501-004","opening_balance_cents":0,"closing_balance_cents":-3000},"#,
            r#"{"account_code":"503-004","opening_balance_cents":0,"closing_balance_cents":-6000}"#
        );
        let trust_moves = concat!(
            r#"{"tx_id":"TX-101","account_code":"503-004","date":"2026-06-10","amount_cents":-3000,"reference":"REF-001","evidence":["bank_transfer_receipt"]},"#,
            r#"{"tx_id":"TX-102","account_code":"501-004","date":"2026-06-10","amount_cents":-3000,"reference":"REF-001","evidence":["bank_transfer_receipt"]},"#,
            r#"{"tx_id":"TX-103","account_code":"503-004","date":"2026-06-10","amount_cents":-3000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}"#
        );
        let trust = multi_ent(ENT_B, ENT_A, "trust", trust_accts, trust_moves, "");
        let out = run_from_str(&pair_doc(&co, &trust, "")).unwrap();
        assert!(out.markdown.contains(
            "(A: `TX-001 [1-2100]`, B: `TX-101 [503-004], TX-102 [501-004], TX-103 [503-004]`,"
        ));
        let m = &out
            .json
            .at("evidence_payload")
            .at("match_results")
            .as_array()
            .unwrap()[0];
        let b_ids: Vec<String> = m
            .at("entity_b_tx_ids")
            .as_array()
            .unwrap()
            .iter()
            .filter_map(to_utf8_str)
            .collect();
        let b_codes: Vec<String> = m
            .at("entity_b_account_codes")
            .as_array()
            .unwrap()
            .iter()
            .filter_map(to_utf8_str)
            .collect();
        assert_eq!(b_ids, vec!["TX-101", "TX-102", "TX-103"]);
        assert_eq!(b_codes, vec!["503-004", "501-004", "503-004"]);
    }

    fn trust_a(extra: &str) -> String {
        ent(ENT_A, ENT_B, "trust", 0, 0, "", extra)
    }

    fn multi_a(accounts: &str, moves: &str, extra: &str) -> String {
        multi_ent(ENT_A, ENT_B, "trust", accounts, moves, extra)
    }

    fn assert_all_err(cases: &[String]) {
        let base_b = ent(ENT_B, ENT_A, "trust", 0, 0, "", "");
        for (i, bad) in cases.iter().enumerate() {
            assert!(
                run_from_str(&pair_doc(bad, &base_b, "")).is_err(),
                "case {i} should fail"
            );
        }
    }

    #[test]
    fn rejects_invalid_multi_account_declarations() {
        let ok =
            r#"{"account_code":"501-004","opening_balance_cents":0,"closing_balance_cents":0}"#;
        let raw_head = format!(
            r#"{{"entity_id":"{ENT_A}","counterparty_id":"{ENT_B}","entity_type":"trust","reporting_period":"2026-06-30","currency":"AUD","source_fingerprint":"{}","movements":[]"#,
            fp('a')
        );
        assert_all_err(&[
            trust_a(&format!(r#","accounts":[{ok}]"#)),
            trust_a(r#","account_codes":["1-2100"]"#),
            format!(r#"{raw_head},"account_codes":["501-004"]}}"#),
            multi_a(ok, "", r#","opening_balance_cents":0"#),
            multi_a("", "", ""),
            format!(r#"{raw_head},"accounts":"bad"}}"#),
            multi_a(&format!("{ok},{ok}"), "", ""),
            multi_a(ok, "", r#","account_codes":"bad""#),
            multi_a(ok, "", r#","account_codes":[123]"#),
            multi_a(ok, "", r#","account_codes":["501-004","501-004"]"#),
            multi_a(ok, "", r#","account_codes":["503-004"]"#),
        ]);
    }

    #[test]
    fn rejects_invalid_multi_account_movements() {
        let ok =
            r#"{"account_code":"501-004","opening_balance_cents":0,"closing_balance_cents":0}"#;
        assert_all_err(&[
            multi_a(
                ok,
                r#"{"tx_id":"TX-001","date":"2026-06-10","amount_cents":10,"reference":"REF-001"}"#,
                "",
            ),
            multi_a(
                ok,
                r#"{"tx_id":"TX-001","account_code":123,"date":"2026-06-10","amount_cents":10,"reference":"REF-001"}"#,
                "",
            ),
            multi_a(
                ok,
                r#"{"tx_id":"TX-001","account_code":"503-004","date":"2026-06-10","amount_cents":10,"reference":"REF-001"}"#,
                "",
            ),
            ent(
                ENT_A,
                ENT_B,
                "trust",
                0,
                0,
                r#"{"tx_id":"TX-001","account_code":"503-004","date":"2026-06-10","amount_cents":10,"reference":"REF-001"}"#,
                "",
            ),
        ]);
    }

    #[test]
    fn rejects_explicit_null_account_code_on_single_account_movement() {
        let mv = r#"{"tx_id":"TX-001","account_code":null,"date":"2026-06-10","amount_cents":10,"reference":"REF-001"}"#;
        let err = run_from_str(&pair_doc(
            &ent(ENT_A, ENT_B, "trust", 0, 0, mv, ""),
            &ent(ENT_B, ENT_A, "trust", 0, 0, "", ""),
            "",
        ))
        .err()
        .unwrap();
        assert!(err.contains("movement 'account_code' must be a string"));
    }

    #[test]
    fn rejects_identity_and_capacity_mismatches() {
        let bad_cp = r#"{"account_code":"501-004","opening_balance_cents":0,"closing_balance_cents":0,"counterparty_id":"ent_000000000000000c"}"#;
        let bad_ten = r#"{"account_code":"501-004","opening_balance_cents":0,"closing_balance_cents":0,"tenant_id":123}"#;
        let bad_cap = r#"{"account_code":"501-004","opening_balance_cents":0,"closing_balance_cents":0,"trustee_capacity":"bare_trustee"}"#;
        assert_all_err(&[
            trust_a(r#","tenant_id":123"#),
            trust_a(r#","tenant_id":"bad_prefix""#),
            trust_a(r#","trustee_capacity":123"#),
            trust_a(r#","trustee_capacity":"own_capacity""#),
            ent(
                ENT_A,
                ENT_B,
                "private_company",
                0,
                0,
                "",
                r#","trustee_capacity":"corporate_trustee""#,
            ),
            multi_a(bad_cp, "", ""),
            multi_a(bad_ten, "", ""),
            multi_a(bad_cap, "", r#","trustee_capacity":"corporate_trustee""#),
        ]);
    }

    #[test]
    fn rejects_multi_account_integer_overflows() {
        let (max, min) = (i64::MAX, i64::MIN);
        let acct = |code: &str, o: i64, c: i64| {
            format!(
                r#"{{"account_code":"{code}","opening_balance_cents":{o},"closing_balance_cents":{c}}}"#
            )
        };
        let two_zero = format!("{},{}", acct("501-004", 0, 0), acct("503-004", 0, 0));
        let sum_ovf = format!(
            r#"{{"tx_id":"TX-001","account_code":"501-004","date":"2026-06-10","amount_cents":{max},"reference":"REF-001"}},{{"tx_id":"TX-002","account_code":"501-004","date":"2026-06-10","amount_cents":1,"reference":"REF-002"}},{{"tx_id":"TX-003","account_code":"503-004","date":"2026-06-10","amount_cents":-10,"reference":"REF-003"}}"#
        );
        assert_all_err(&[
            multi_a(
                &format!("{},{}", acct("501-004", max, 0), acct("503-004", 1, 0)),
                "",
                "",
            ),
            multi_a(
                &format!("{},{}", acct("501-004", 0, max), acct("503-004", 0, 1)),
                "",
                "",
            ),
            multi_a(&two_zero, &sum_ovf, ""),
            multi_a(
                &acct("501-004", max, 0),
                r#"{"tx_id":"TX-001","account_code":"501-004","date":"2026-06-10","amount_cents":1,"reference":"REF-001"}"#,
                "",
            ),
            multi_a(&acct("501-004", min, 1), "", ""),
        ]);
    }

    #[test]
    fn one_company_account_cannot_hide_a_loan_in_another() {
        let screened = |accounts: &str, moves: &str| {
            let out = run_from_str(&pair_doc(
                &multi_ent(ENT_A, ENT_B, "private_company", accounts, moves, ""),
                &ent(ENT_B, ENT_A, "individual_associate", 0, 0, "", ""),
                "",
            ))
            .unwrap();
            let outcome = out.json.at("evidence_payload").at("div7a_screening");
            let outcome = to_utf8_str(outcome.at("outcome")).unwrap();
            (outcome, out)
        };
        let (outcome, out) = screened(
            concat!(
                r#"{"account_code":"501-004","opening_balance_cents":10000000,"closing_balance_cents":10000000},"#,
                r#"{"account_code":"503-004","opening_balance_cents":-10000000,"closing_balance_cents":-10000000}"#
            ),
            "",
        );
        assert_eq!(outcome, "loan_documentation_required");
        assert!(out.json.at("status").is_str("REVIEW"));
        assert!(
            out.markdown.contains(
                "(501-004 opening $100000.00, closing $100000.00; 503-004 opening -$100000.00, closing -$100000.00)"
            ),
            "{}",
            out.markdown
        );
        // A loan drawn and repaid in one account on one day, against a debt in another.
        let (outcome, _) = screened(
            concat!(
                r#"{"account_code":"501-004","opening_balance_cents":0,"closing_balance_cents":0},"#,
                r#"{"account_code":"503-004","opening_balance_cents":-90000,"closing_balance_cents":-90000}"#
            ),
            concat!(
                r#"{"tx_id":"TX-001","account_code":"501-004","date":"2026-06-10","amount_cents":5000,"reference":"REF-001","evidence":["bank_transfer_receipt"]},"#,
                r#"{"tx_id":"TX-002","account_code":"501-004","date":"2026-06-10","amount_cents":-5000,"reference":"REF-002","evidence":["bank_transfer_receipt"]}"#
            ),
        );
        assert_eq!(outcome, "insufficient_evidence_for_classification");
        // A company that only owes shows no exposure in either account.
        let (outcome, out) = screened(
            concat!(
                r#"{"account_code":"501-004","opening_balance_cents":-5000,"closing_balance_cents":-5000},"#,
                r#"{"account_code":"503-004","opening_balance_cents":0,"closing_balance_cents":0}"#
            ),
            "",
        );
        assert_eq!(outcome, "no_screening_indicator_detected");
        assert!(!out.markdown.contains("lending exposure"));
    }

    #[test]
    fn a_field_the_tie_out_does_not_read_is_refused() {
        let b = ent(ENT_B, ENT_A, "trust", 0, 0, "", "");
        let account = r#"{"account_code":"501-004","opening_balance_cents":0,"closing_balance_cents":0,"currency":"USD"}"#;
        let movement = r#"{"tx_id":"TX-001","date":"2026-06-10","amount_cents":0,"reference":"REF-001","out_of_scop":true}"#;
        for (context, a, extra) in [
            (
                "inter-entity-tieout input",
                ent(ENT_A, ENT_B, "trust", 0, 0, "", ""),
                r#","max_timing_day":0"#,
            ),
            (
                "entity",
                ent(ENT_A, ENT_B, "trust", 0, 0, "", r#","is_upe":true"#),
                "",
            ),
            (
                "entity account",
                multi_ent(ENT_A, ENT_B, "trust", account, "", ""),
                "",
            ),
            (
                "movement",
                ent(ENT_A, ENT_B, "trust", 0, 0, movement, ""),
                "",
            ),
        ] {
            assert_eq!(
                run_from_str(&pair_doc(&a, &b, extra)).err(),
                Some(format!("unexpected field in {context}"))
            );
        }
    }
}
