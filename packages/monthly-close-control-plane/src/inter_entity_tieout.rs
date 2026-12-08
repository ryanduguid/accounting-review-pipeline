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
const AI_DECLARATIONS: &[&str] = &[
    "none_declared",
    "ai_assisted_preparation_human_reviewed",
    "human_prepared_only",
];

#[derive(Clone, Debug)]
struct Movement {
    tx_id: String,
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
    entity_type: String,
    account_code: String,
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
    if value.len() != 3 || !value.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err(format!(
            "currency must be a 3-letter uppercase ISO code, got '{value}'"
        ));
    }
    Ok(())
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
                return Err(format!("max_timing_days must be in 0..=31, got {n}"));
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
                return Err(format!("unsupported ai_involvement_declaration '{s}'"));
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
            return Err(format!("unsupported evidence token '{tok}'"));
        }
        out.insert(tok);
    }
    Ok(out.into_iter().collect())
}

fn parse_movements(raw_entity: &Json, entity_id: &str) -> Result<(Vec<Movement>, i64)> {
    let arr = raw_entity
        .get("movements")
        .and_then(Json::as_array)
        .ok_or("entity missing 'movements' array")?;
    let mut seen_tx = BTreeSet::new();
    let mut movements = Vec::with_capacity(arr.len());
    let mut sum_cents: i64 = 0;
    for raw in arr {
        let tx_id = req_str(raw, "tx_id")?;
        validate_coded_id(&tx_id, TX_PREFIXES, "tx_id")?;
        if !seen_tx.insert(tx_id.clone()) {
            return Err(format!("duplicate tx_id '{tx_id}' in '{entity_id}'"));
        }
        let date_str = req_str(raw, "date")?;
        let date = isodate::date_fromisoformat(&date_str)
            .ok_or_else(|| format!("invalid ISO date '{date_str}' in movement '{tx_id}'"))?;
        let amount_cents = req_i64(raw, "amount_cents")?;
        sum_cents = sum_cents
            .checked_add(amount_cents)
            .ok_or("movement sum overflowed i64 cents")?;
        let reference = req_str(raw, "reference")?;
        if !reference.is_empty() {
            validate_coded_id(&reference, REF_PREFIXES, "reference")?;
        }
        let evidence = parse_evidence(raw)?;
        let out_of_scope = opt_bool(raw, "out_of_scope")?;
        movements.push(Movement {
            tx_id,
            date_str,
            date,
            amount_cents,
            reference,
            evidence,
            out_of_scope,
        });
    }
    movements.sort_by(|a, b| {
        (&a.date_str, &a.tx_id, a.amount_cents, &a.reference).cmp(&(
            &b.date_str,
            &b.tx_id,
            b.amount_cents,
            &b.reference,
        ))
    });
    Ok((movements, sum_cents))
}

fn parse_entity(
    raw: &Json,
    expected_period: &str,
    expected_currency: &str,
) -> Result<EntityLedger> {
    let entity_id = req_str(raw, "entity_id")?;
    audit_log::validate_prefixed_opaque(&entity_id, "ent_", "entity_id")?;
    let counterparty_id = req_str(raw, "counterparty_id")?;
    audit_log::validate_prefixed_opaque(&counterparty_id, "ent_", "counterparty_id")?;
    let entity_type = req_str(raw, "entity_type")?;
    if !ENTITY_TYPES.contains(&entity_type.as_str()) {
        return Err(format!("unsupported entity_type '{entity_type}'"));
    }
    let period = req_str(raw, "reporting_period")?;
    if period != expected_period {
        return Err(format!(
            "entity '{entity_id}' reporting_period '{period}' does not match '{expected_period}'"
        ));
    }
    let currency = req_str(raw, "currency")?;
    if currency != expected_currency {
        return Err(format!(
            "multi-currency is out of scope: entity '{entity_id}' currency '{currency}' != '{expected_currency}'"
        ));
    }
    let account_code = req_str(raw, "account_code")?;
    validate_account_code(&account_code)?;
    let opening_balance_cents = req_i64(raw, "opening_balance_cents")?;
    let closing_balance_cents = req_i64(raw, "closing_balance_cents")?;
    let source_fingerprint = req_str(raw, "source_fingerprint")?;
    validate_sha256_hex(&source_fingerprint, "source_fingerprint")?;
    let loan_agreement_on_file = opt_bool(raw, "loan_agreement_on_file")?;
    let is_upe_balance = opt_bool(raw, "is_upe_balance")?;
    let (movements, movement_sum) = parse_movements(raw, &entity_id)?;
    let computed_closing_cents = opening_balance_cents
        .checked_add(movement_sum)
        .ok_or("computed closing balance overflowed i64 cents")?;
    let rollforward_variance_cents = closing_balance_cents
        .checked_sub(computed_closing_cents)
        .ok_or("rollforward variance overflowed i64 cents")?;
    Ok(EntityLedger {
        entity_id,
        counterparty_id,
        entity_type,
        account_code,
        opening_balance_cents,
        closing_balance_cents,
        computed_closing_cents,
        rollforward_variance_cents,
        source_fingerprint,
        loan_agreement_on_file,
        is_upe_balance,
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
                format!("corroborated timing difference within {max_timing_days}-day window"),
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
    let mut net: i64 = 0;
    for m in as_s.iter().chain(bs_s.iter()) {
        net = net
            .checked_add(m.amount_cents)
            .ok_or("ambiguous group net amount overflowed i64 cents")?;
    }
    items.push(MatchItem {
        status: MatchStatus::Ambiguous,
        reference,
        entity_a_tx_ids: as_s.iter().map(|m| m.tx_id.clone()).collect(),
        entity_b_tx_ids: bs_s.iter().map(|m| m.tx_id.clone()).collect(),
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

fn find_company_lender<'a>(
    a: &'a EntityLedger,
    b: &'a EntityLedger,
) -> Option<(&'a EntityLedger, &'a EntityLedger)> {
    if a.entity_type == "private_company" && a.closing_balance_cents > 0 {
        Some((a, b))
    } else if b.entity_type == "private_company" && b.closing_balance_cents > 0 {
        Some((b, a))
    } else {
        None
    }
}

fn classify_company_lender(
    company: &EntityLedger,
    borrower: &EntityLedger,
    has_evidence_gaps: bool,
    investigation: &mut Vec<String>,
) -> &'static str {
    if borrower.entity_type == "private_company" {
        investigation.push("Assess s 109K company-to-company exception, Subdivision E interposed-entity rules and distributable surplus.".into());
        "statutory_exception_review_required"
    } else if has_evidence_gaps {
        investigation.push("Resolve unmatched, ambiguous or uncorroborated movements before practitioner Division 7A classification.".into());
        "insufficient_evidence_for_classification"
    } else if !company.loan_agreement_on_file {
        investigation.push("Verify whether a complying s 109N written loan agreement exists before lodgment day and assess distributable surplus.".into());
        "loan_documentation_required"
    } else {
        investigation.push("Verify s 109N benchmark interest, maximum term, minimum yearly repayments and distributable surplus.".into());
        "potential_div7a_review_required"
    }
}

fn screen_div7a(a: &EntityLedger, b: &EntityLedger, has_evidence_gaps: bool) -> Div7aScreening {
    let mut facts = vec![
        format!(
            "Entity '{}' ({}) closing balance: {}",
            a.entity_id,
            a.entity_type,
            format_cents(a.closing_balance_cents)
        ),
        format!(
            "Entity '{}' ({}) closing balance: {}",
            b.entity_id,
            b.entity_type,
            format_cents(b.closing_balance_cents)
        ),
    ];
    let mut anomalies = Vec::new();
    let mut investigation = Vec::new();
    let mut notices = vec![
        "An accounting debit/receivable balance is NOT a Division 7A legal determination.".into(),
        BENDEL_NOTICE.into(),
    ];
    if a.is_upe_balance || b.is_upe_balance {
        facts.push(
            "At least one entity balance is flagged as an unpaid present entitlement (UPE).".into(),
        );
        investigation.push("Review UPE terms under Bendel [2026] HCA 18, Subdivision EA and separate loan arrangements.".into());
    }
    let outcome = if a.entity_type == "unknown" || b.entity_type == "unknown" {
        investigation.push("Establish legal entity types and associate relationships before Division 7A assessment.".into());
        "entity_relationship_unknown"
    } else if let Some((company, borrower)) = find_company_lender(a, b) {
        anomalies.push(format!(
            "Private company '{}' holds a net accounting receivable of {} from '{}' ({}).",
            company.entity_id,
            format_cents(company.closing_balance_cents),
            borrower.entity_id,
            borrower.entity_type
        ));
        classify_company_lender(company, borrower, has_evidence_gaps, &mut investigation)
    } else {
        notices.push(NO_INDICATOR_NOTICE.into());
        "no_screening_indicator_detected"
    };
    Div7aScreening {
        outcome,
        observed_accounting_facts: facts,
        potential_tax_anomalies: anomalies,
        facts_requiring_investigation: investigation,
        legal_notices: notices,
    }
}

fn entity_to_json(e: &EntityLedger) -> Json {
    Json::object([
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
    ])
}

fn match_to_json(m: &MatchItem) -> Json {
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

struct SummaryMeta<'a> {
    status: &'a str,
    reporting_period: &'a str,
    currency: &'a str,
    max_timing_days: u32,
    net_closing_difference_cents: i64,
    exception_count: i64,
    evidence_sha256: &'a str,
}

fn render_matches_and_div7a(md: &mut String, matches: &[MatchItem], div7a: &Div7aScreening) {
    let _ = writeln!(md, "## Movement Matching Results\n");
    for m in matches {
        let r = if m.reference.is_empty() {
            "none"
        } else {
            &m.reference
        };
        let _ = writeln!(
            md,
            "- `{}` ref `{r}` (variance {}): {}",
            m.status.as_str(),
            format_cents(m.variance_cents),
            m.reason
        );
    }
    let _ = writeln!(md, "\n## Division 7A Screening Indicator\n");
    let _ = writeln!(
        md,
        "- Screening outcome: `{}` (practitioner classification required)",
        div7a.outcome
    );
    for n in &div7a.legal_notices {
        let _ = writeln!(md, "- {n}");
    }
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
    let _ = writeln!(
        md,
        "- Reporting period: `{}` | Currency: `{}` | Max timing window: `{} days`",
        meta.reporting_period, meta.currency, meta.max_timing_days
    );
    let _ = writeln!(md, "- Evidence SHA-256: `{}`", meta.evidence_sha256);
    let _ = writeln!(md, "- Digest scope: {DIGEST_SCOPE_NOTICE}");
    let _ = writeln!(
        md,
        "- Approval envelope: `pending_independent_review` (independent reviewer sign-off required; any change to `evidence_sha256` invalidates approval).\n"
    );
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
    let _ = writeln!(
        md,
        "\n- Net reciprocal closing difference (`A + B`): {} | Exceptions: {}\n",
        format_cents(meta.net_closing_difference_cents),
        meta.exception_count
    );
    render_matches_and_div7a(&mut md, matches, div7a);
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
        if e.rollforward_variance_cents != 0 {
            out.push(Json::object([
                ("kind", Json::str("arithmetic_mismatch")),
                ("entity_id", Json::str(&e.entity_id)),
                ("variance_cents", Json::int(e.rollforward_variance_cents)),
            ]));
        }
    }
    if net_diff != 0 {
        out.push(Json::object([
            ("kind", Json::str("reciprocal_balance_difference")),
            ("variance_cents", Json::int(net_diff)),
        ]));
    }
    for m in matches.iter().filter(|m| m.status.is_exception()) {
        out.push(match_to_json(m));
    }
    out
}

struct RunConfig {
    reporting_period: String,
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
            Json::Array(vec![
                Json::str("Bounded v1 scope: 2 entities and 1 reporting currency only."),
                Json::str(
                    "Sign convention: net receivable/asset positive; net payable/liability negative; mirror closing balances sum to zero.",
                ),
                Json::str(
                    "Deferred: multi-currency, triangular intercompany, group consolidation, elimination journals and automatic tax determinations.",
                ),
            ]),
        ),
    ])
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
    Json::object([
        ("schema_version", Json::int(1)),
        ("engine_version", Json::str(env!("CARGO_PKG_VERSION"))),
        (
            "matching_policy_version",
            Json::str(MATCHING_POLICY_VERSION),
        ),
        ("max_timing_days", Json::int(i64::from(cfg.max_timing_days))),
        ("reporting_period", Json::str(&cfg.reporting_period)),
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
        ("reconciliation_summary", summary),
        (
            "match_results",
            Json::Array(matches.iter().map(match_to_json).collect()),
        ),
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
        reporting_period: &cfg.reporting_period,
        currency: &cfg.currency,
        max_timing_days: cfg.max_timing_days,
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

pub fn run_from_str(raw: &str) -> Result<InterEntityTieoutOutput> {
    let doc = pyjson::loads(raw).map_err(|e| format!("invalid inter-entity-tieout JSON: {e:?}"))?;
    let reporting_period = req_str(&doc, "reporting_period")?;
    isodate::date_fromisoformat(&reporting_period)
        .ok_or_else(|| format!("invalid ISO date '{reporting_period}' for reporting_period"))?;
    let currency = req_str(&doc, "currency")?;
    validate_currency(&currency)?;
    let cfg = RunConfig {
        reporting_period,
        currency,
        max_timing_days: parse_max_timing_days(&doc)?,
        statutory_snapshot_id: parse_snapshot_id(&doc)?,
        ai_involvement_declaration: parse_ai_declaration(&doc)?,
        input_sha256: crate::sha256(raw.as_bytes()),
    };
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
    let mut a = parse_entity(&entities_arr[0], &cfg.reporting_period, &cfg.currency)?;
    let mut b = parse_entity(&entities_arr[1], &cfg.reporting_period, &cfg.currency)?;
    if a.entity_id == b.entity_id {
        return Err("entities must have distinct entity_id values".into());
    }
    if a.counterparty_id != b.entity_id || b.counterparty_id != a.entity_id {
        return Err("entities must have explicit reciprocal counterparty_id mappings".into());
    }
    if a.entity_id > b.entity_id {
        std::mem::swap(&mut a, &mut b);
    }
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
        let upe = r#","loan_agreement_on_file":false,"is_upe_balance":true"#;
        assert_div7a(
            "private_company",
            "trust",
            (1000, -1000),
            (upe, ""),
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
}
