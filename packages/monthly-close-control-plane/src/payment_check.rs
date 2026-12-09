// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Deterministic Australian Direct Entry (ABA) batch validator, supplier
//! bank-detail change gate (`HOLD_BANK_DETAIL_CHANGE`), out-of-band callback
//! SHA-256 verification and duplicate payment detector.
//!
//! Security boundary: raw BSBs and full bank account numbers are NEVER emitted
//! in JSON reports, Markdown workpapers, stdout, stderr or error messages.
//! SHA-256 hashes prove evidence integrity only, not payment authorisation or
//! bank-account ownership; this command never auto-releases or posts payments.

use crate::{
    Result,
    clearing_tieout::{format_cents, read_input_no_follow, resolve_output_paths, write_atomic},
    isodate,
    pyjson::{self, Json},
    redact,
};
use num_traits::ToPrimitive;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    path::Path,
};

pub const SCHEMA_VERSION: i64 = 1;
pub const CODE_HOLD_BANK_DETAIL_CHANGE: &str = "HOLD_BANK_DETAIL_CHANGE";
pub const CODE_CALLBACK_VERIFIED: &str = "CALLBACK_VERIFIED";
pub const CODE_SUPPLIER_IDENTITY_MISMATCH: &str = "SUPPLIER_IDENTITY_MISMATCH";
pub const CODE_DUPLICATE_PAYMENT: &str = "DUPLICATE_PAYMENT";
pub const CODE_DUPLICATE_SUPPLIER_AMOUNT: &str = "DUPLICATE_SUPPLIER_AMOUNT";
pub const REVIEW_NOTICE: &str = "This payment check is a review aid only. It never auto-releases, approves or posts payments. Offline JSON callback files record structured practitioner attestation only (not cryptographic authentication); CALLBACK_VERIFIED exits 2 (REVIEW, never 0 PASS) and requires independent practitioner review, sign-off and bank-portal authorisation before any payment release.";
pub const CALLBACK_ATTESTATION_NOTICE: &str = "Offline JSON callback files record structured practitioner attestation only (not cryptographic authentication); CALLBACK_VERIFIED exits 2 (REVIEW, never 0 PASS) and requires practitioner review and sign-off before any payment release.";
pub const MUTABLE_TITLE_WARNING: &str = "ABA account_title is mutable and not proof of supplier identity; verify against the underlying supplier invoice before payment release unless an independent baseline supplier reference matched.";
pub const DIGEST_SCOPE_NOTICE: &str = "SHA-256 hashes prove evidence integrity only, not payment authorisation or bank-account ownership; never auto-release or auto-post payments.";

const VALID_CREDIT_CODES: &[&str] = &["50", "51", "52", "53", "54", "55", "56", "57"];
const VALID_DEBIT_CODE: &str = "13";

#[derive(Clone, Debug)]
struct AbaHeader {
    reel_sequence: String,
    financial_institution: String,
    user_name: String,
    user_id: String,
    description: String,
    processing_date_ddmmyy: String,
    processing_date_iso: String,
    processing_date: isodate::Date,
}

#[derive(Clone, Debug)]
struct AbaDetail {
    line_number: usize,
    record_index: usize,
    bsb: String,
    account_number: String,
    indicator: String,
    tx_code: String,
    is_credit: bool,
    amount_cents: i64,
    account_title: String,
    payee_key: String,
    lodgement_ref: String,
    trace_bsb: String,
    trace_account: String,
    remitter: String,
    withholding_tax_cents: i64,
    bank_detail_sha256: String,
    destination_tuple_sha256: String,
    trace_bank_detail_sha256: String,
}

#[derive(Clone, Debug)]
struct AbaTrailer {
    net_total_cents: i64,
    credit_total_cents: i64,
    debit_total_cents: i64,
    record_count: usize,
}

#[derive(Clone, Debug)]
struct AbaFile {
    header: AbaHeader,
    details: Vec<AbaDetail>,
    credit_total_cents: i64,
    debit_total_cents: i64,
    net_total_cents: i64,
    credit_count: usize,
    debit_count: usize,
    withholding_total_cents: i64,
}

#[derive(Clone, Debug)]
struct BaselineEntry {
    bank_detail_sha256: String,
    supplier_ref: Option<String>,
    expected_lodgement_prefix: Option<String>,
    raw_tokens: Vec<String>,
}

#[derive(Clone, Debug)]
struct CallbackEntry {
    callback_id: String,
    payee_key: String,
    destination_tuple_sha256: String,
    batch_sha256: String,
    baseline_sha256: String,
    practitioner: String,
    timestamp: String,
    timestamp_utc_secs: i64,
    expires_at: String,
    expires_at_utc_secs: i64,
    expires_at_date_ord: i32,
    revoked: bool,
    note: Option<String>,
    metadata_valid: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum GateStatus {
    VerifiedBaseline,
    CallbackVerified,
    HoldBankDetailChange,
}

impl GateStatus {
    fn as_str(&self) -> &'static str {
        match self {
            Self::VerifiedBaseline => "VERIFIED_BASELINE",
            Self::CallbackVerified => CODE_CALLBACK_VERIFIED,
            Self::HoldBankDetailChange => CODE_HOLD_BANK_DETAIL_CHANGE,
        }
    }
}

#[derive(Clone, Debug)]
struct RecordEvaluation {
    detail: AbaDetail,
    gate_status: GateStatus,
    baseline_status: &'static str,
    identity_status: &'static str,
    identity_warning: Option<&'static str>,
    callback_status: &'static str,
    callback_id: Option<String>,
    practitioner: Option<String>,
    timestamp: Option<String>,
    expires_at: Option<String>,
    callback_note: Option<String>,
    reason: String,
}

#[derive(Clone, Debug)]
struct DuplicateFlag {
    code: &'static str,
    duplicate_kind: &'static str,
    record_indices: Vec<usize>,
    line_numbers: Vec<usize>,
    payee_key: String,
    amount_cents: i64,
    bank_detail_hashes: Vec<String>,
    reason: String,
}

#[derive(Debug)]
pub struct PaymentCheckOutput {
    pub json: Json,
    pub markdown: String,
}

pub fn normalise_payee_key(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn normalise_single_space(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn mask_bsb() -> &'static str {
    "***-***"
}

pub fn mask_account(acct: &str) -> String {
    if acct.len() <= 4 {
        "***".to_string()
    } else {
        format!("***{}", &acct[acct.len() - 3..])
    }
}

pub fn compute_bank_detail_sha256(bsb: &str, account_number: &str) -> String {
    let payload = Json::object([
        ("schema", Json::str("arp.bank_detail.v1")),
        ("bsb", Json::str(bsb)),
        ("account_number", Json::str(account_number)),
    ]);
    crate::sha256(pyjson::dumps(&payload, true).as_bytes())
}

pub fn compute_destination_tuple_sha256(
    payee_key: &str,
    bsb: &str,
    account_number: &str,
    account_title: &str,
) -> String {
    let payload = Json::object([
        ("schema", Json::str("arp.destination_tuple.v1")),
        ("payee_key", Json::str(payee_key)),
        ("bsb", Json::str(bsb)),
        ("account_number", Json::str(account_number)),
        ("account_title", Json::str(account_title)),
    ]);
    crate::sha256(pyjson::dumps(&payload, true).as_bytes())
}

fn is_valid_bsb_hyphen(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 7
        && b[3] == b'-'
        && b[..3].iter().all(u8::is_ascii_digit)
        && b[4..].iter().all(u8::is_ascii_digit)
}

fn normalise_baseline_bsb(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if is_valid_bsb_hyphen(trimmed) {
        return Ok(trimmed.to_string());
    }
    if trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(format!("{}-{}", &trimmed[..3], &trimmed[3..]));
    }
    Err("invalid BSB format (expected NNN-NNN)".into())
}

fn validate_account_str(raw: &str, context: &str) -> Result<String> {
    let trimmed = raw.trim();
    let ok = (1..=9).contains(&trimmed.len())
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && trimmed.bytes().any(|b| b.is_ascii_digit());
    if !ok {
        return Err(format!("{context}: invalid non-empty account number"));
    }
    Ok(trimmed.to_string())
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn push_bsb_tokens(set: &mut BTreeSet<String>, raw_bsb: &str) {
    let norm = raw_bsb.trim().to_ascii_lowercase();
    set.insert(norm.replace('-', ""));
    set.insert(norm);
}

fn push_acct_token(set: &mut BTreeSet<String>, raw_acct: &str) {
    set.insert(raw_acct.trim().to_ascii_lowercase());
}

fn collect_sensitive_tokens(
    aba: &AbaFile,
    baseline: &BTreeMap<String, BaselineEntry>,
) -> Vec<String> {
    let mut set = BTreeSet::new();
    for d in &aba.details {
        push_bsb_tokens(&mut set, &d.bsb);
        push_bsb_tokens(&mut set, &d.trace_bsb);
        push_acct_token(&mut set, &d.account_number);
        push_acct_token(&mut set, &d.trace_account);
    }
    for entry in baseline.values() {
        for tok in &entry.raw_tokens {
            push_acct_token(&mut set, tok);
        }
    }
    let mut tokens: Vec<String> = set.into_iter().collect();
    tokens.sort_by_key(|s| std::cmp::Reverse(s.len()));
    tokens
}

fn has_alnum_boundary(text: &str, start: usize, end: usize) -> bool {
    let prev_ok = text[..start]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_alphanumeric());
    let next_ok = text[end..]
        .chars()
        .next()
        .is_none_or(|c| !c.is_alphanumeric());
    prev_ok && next_ok
}

fn replace_ascii_ci(text: &str, needle: &str, boundary_only: bool) -> String {
    let lower_needle = needle.to_ascii_lowercase();
    if lower_needle.is_empty() || text.len() < lower_needle.len() {
        return text.to_string();
    }
    let lower_text = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    while let Some(rel) = lower_text[cursor..].find(&lower_needle) {
        let start = cursor + rel;
        let end = start + lower_needle.len();
        if text.is_char_boundary(start)
            && text.is_char_boundary(end)
            && (!boundary_only || has_alnum_boundary(text, start, end))
        {
            out.push_str(&text[cursor..start]);
            out.push_str("***");
            cursor = end;
        } else {
            let step = lower_text[start..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&text[cursor..start + step]);
            cursor = start + step;
        }
    }
    out.push_str(&text[cursor..]);
    out
}

fn scrub_text(raw: &str, secrets: &[String]) -> String {
    let mut cleaned = raw.to_string();
    for secret in secrets {
        cleaned = replace_ascii_ci(&cleaned, secret, secret.len() <= 4);
    }
    redact::credentials(&cleaned)
}

fn split_aba_lines(raw: &str) -> Result<Vec<&str>> {
    if raw.is_empty() {
        return Err("ABA file is empty".into());
    }
    if !raw.is_ascii() {
        return Err("ABA file must contain ASCII characters only".into());
    }
    let trimmed = raw
        .strip_suffix("\r\n")
        .or_else(|| raw.strip_suffix('\n'))
        .unwrap_or(raw);
    let mut lines = Vec::new();
    for (idx, raw_line) in trimmed.split('\n').enumerate() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.bytes().any(|b| !(0x20..=0x7e).contains(&b)) {
            return Err(format!(
                "ABA line {} contains invalid control or non-printable character",
                idx + 1
            ));
        }
        if line.len() != 120 {
            return Err(format!(
                "ABA line {} has length {}, expected 120 bytes",
                idx + 1,
                line.len()
            ));
        }
        lines.push(line);
    }
    if lines.len() < 3 {
        return Err(
            "ABA file must contain a Type 0 header, at least 1 Type 1 detail record and a Type 7 trailer"
                .into(),
        );
    }
    Ok(lines)
}

fn parse_aba_date(ddmmyy: &str) -> Result<(isodate::Date, String)> {
    if ddmmyy.len() != 6 || !ddmmyy.bytes().all(|b| b.is_ascii_digit()) {
        return Err("ABA header processing date must be 6 digits (DDMMYY)".into());
    }
    let dd: u32 = ddmmyy[0..2].parse().unwrap();
    let mm: u32 = ddmmyy[2..4].parse().unwrap();
    let yy: i32 = ddmmyy[4..6].parse().unwrap();
    let date = isodate::Date::new(2000 + yy, mm, dd)
        .ok_or("ABA header processing date is not a valid DDMMYY calendar date")?;
    let iso = date.iso();
    Ok((date, iso))
}

fn all_spaces(slice: &str) -> bool {
    slice.bytes().all(|b| b == b' ')
}

fn parse_digits_u64(slice: &str, context: &str) -> Result<u64> {
    if !slice.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("{context} must contain ASCII digits only"));
    }
    Ok(slice.parse().unwrap())
}

fn parse_header(line: &str) -> Result<AbaHeader> {
    if !line.starts_with('0') {
        return Err("ABA first record must be Type 0 descriptive header".into());
    }
    if !all_spaces(&line[1..18]) || !all_spaces(&line[23..30]) || !all_spaces(&line[80..120]) {
        return Err("ABA Type 0 header blank fields must contain spaces".into());
    }
    let reel_sequence = &line[18..20];
    let _ = parse_digits_u64(reel_sequence, "ABA header reel sequence")?;
    let fi = &line[20..23];
    if !fi
        .bytes()
        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    {
        return Err("ABA header financial institution code must be 3 uppercase characters".into());
    }
    let user_name = normalise_single_space(&line[30..56]);
    let description = normalise_single_space(&line[62..74]);
    if user_name.is_empty() || description.is_empty() {
        return Err("ABA header user name and description must not be blank".into());
    }
    let user_id = &line[56..62];
    let _ = parse_digits_u64(user_id, "ABA header APCA user ID")?;
    let processing_date_ddmmyy = line[74..80].to_string();
    let (processing_date, processing_date_iso) = parse_aba_date(&processing_date_ddmmyy)?;
    Ok(AbaHeader {
        reel_sequence: reel_sequence.to_string(),
        financial_institution: fi.to_string(),
        user_name,
        user_id: user_id.to_string(),
        description,
        processing_date_ddmmyy,
        processing_date_iso,
        processing_date,
    })
}

fn parse_tx_code(code: &str, line_no: usize) -> Result<bool> {
    if code == VALID_DEBIT_CODE {
        Ok(false)
    } else if VALID_CREDIT_CODES.contains(&code) {
        Ok(true)
    } else {
        Err(format!(
            "ABA line {line_no}: unsupported transaction code (expected 13 or 50..57)"
        ))
    }
}

fn check_aba_bsb(bsb: &str, line_no: usize, role: &str) -> Result<String> {
    if !is_valid_bsb_hyphen(bsb) {
        return Err(format!("ABA line {line_no}: {role} BSB must match NNN-NNN"));
    }
    Ok(bsb.to_string())
}

struct DetailParts {
    bsb: String,
    account_number: String,
    indicator: String,
    tx_code: String,
    is_credit: bool,
    amount_cents: i64,
    account_title: String,
    trace_bsb: String,
    trace_account: String,
    withholding_tax_cents: i64,
}

fn parse_detail_parts(line: &str, line_no: usize) -> Result<DetailParts> {
    if !line.starts_with('1') {
        return Err(format!("ABA line {line_no}: expected Type 1 detail record"));
    }
    let bsb = check_aba_bsb(&line[1..8], line_no, "destination")?;
    let account_number =
        validate_account_str(&line[8..17], &format!("ABA line {line_no} destination"))?;
    let indicator = &line[17..18];
    if !matches!(indicator, " " | "N" | "W" | "X" | "Y") {
        return Err(format!("ABA line {line_no}: invalid Type 1 indicator"));
    }
    let tx_code = &line[18..20];
    let is_credit = parse_tx_code(tx_code, line_no)?;
    let amount_cents =
        parse_digits_u64(&line[20..30], &format!("ABA line {line_no} amount"))? as i64;
    let account_title = normalise_single_space(&line[30..62]);
    if account_title.is_empty() {
        return Err(format!(
            "ABA line {line_no}: account title must not be blank"
        ));
    }
    let trace_bsb = check_aba_bsb(&line[80..87], line_no, "trace")?;
    let trace_account = validate_account_str(&line[87..96], &format!("ABA line {line_no} trace"))?;
    let withholding_tax_cents = parse_digits_u64(
        &line[112..120],
        &format!("ABA line {line_no} withholding tax"),
    )? as i64;
    Ok(DetailParts {
        bsb,
        account_number,
        indicator: indicator.to_string(),
        tx_code: tx_code.to_string(),
        is_credit,
        amount_cents,
        account_title,
        trace_bsb,
        trace_account,
        withholding_tax_cents,
    })
}

fn parse_detail(line: &str, line_no: usize, record_index: usize) -> Result<AbaDetail> {
    let p = parse_detail_parts(line, line_no)?;
    let payee_key = normalise_payee_key(&p.account_title);
    let bank_detail_sha256 = compute_bank_detail_sha256(&p.bsb, &p.account_number);
    let destination_tuple_sha256 =
        compute_destination_tuple_sha256(&payee_key, &p.bsb, &p.account_number, &p.account_title);
    let trace_bank_detail_sha256 = compute_bank_detail_sha256(&p.trace_bsb, &p.trace_account);
    Ok(AbaDetail {
        line_number: line_no,
        record_index,
        bsb: p.bsb,
        account_number: p.account_number,
        indicator: p.indicator,
        tx_code: p.tx_code,
        is_credit: p.is_credit,
        amount_cents: p.amount_cents,
        account_title: p.account_title,
        payee_key,
        lodgement_ref: normalise_single_space(&line[62..80]),
        trace_bsb: p.trace_bsb,
        trace_account: p.trace_account,
        remitter: normalise_single_space(&line[96..112]),
        withholding_tax_cents: p.withholding_tax_cents,
        bank_detail_sha256,
        destination_tuple_sha256,
        trace_bank_detail_sha256,
    })
}

fn parse_trailer(line: &str, line_no: usize) -> Result<AbaTrailer> {
    if !line.starts_with('7') {
        return Err(format!(
            "ABA line {line_no}: last record must be Type 7 file total trailer"
        ));
    }
    if &line[1..8] != "999-999" {
        return Err("ABA Type 7 trailer must carry '999-999' in BSB field".into());
    }
    if !all_spaces(&line[8..20]) || !all_spaces(&line[50..74]) || !all_spaces(&line[80..120]) {
        return Err("ABA Type 7 trailer blank fields must contain spaces".into());
    }
    let net_total_cents = parse_digits_u64(&line[20..30], "ABA trailer net total")? as i64;
    let credit_total_cents = parse_digits_u64(&line[30..40], "ABA trailer credit total")? as i64;
    let debit_total_cents = parse_digits_u64(&line[40..50], "ABA trailer debit total")? as i64;
    let record_count = parse_digits_u64(&line[74..80], "ABA trailer record count")? as usize;
    Ok(AbaTrailer {
        net_total_cents,
        credit_total_cents,
        debit_total_cents,
        record_count,
    })
}

fn verify_trailer_totals(
    details: &[AbaDetail],
    trailer: &AbaTrailer,
) -> Result<(i64, i64, i64, usize, usize, i64)> {
    let (mut credit_sum, mut debit_sum, mut wht_sum) = (0i128, 0i128, 0i128);
    let (mut credit_count, mut debit_count) = (0usize, 0usize);
    for d in details {
        if d.is_credit {
            credit_sum += i128::from(d.amount_cents);
            credit_count += 1;
        } else {
            debit_sum += i128::from(d.amount_cents);
            debit_count += 1;
        }
        wht_sum += i128::from(d.withholding_tax_cents);
    }
    let net_sum = (credit_sum - debit_sum).abs();
    if trailer.record_count != details.len()
        || i128::from(trailer.credit_total_cents) != credit_sum
        || i128::from(trailer.debit_total_cents) != debit_sum
        || i128::from(trailer.net_total_cents) != net_sum
    {
        return Err("ABA Type 7 control totals do not match Type 1 detail records".into());
    }
    Ok((
        trailer.credit_total_cents,
        trailer.debit_total_cents,
        trailer.net_total_cents,
        credit_count,
        debit_count,
        wht_sum as i64,
    ))
}

fn parse_aba(raw: &str) -> Result<AbaFile> {
    let lines = split_aba_lines(raw)?;
    let header = parse_header(lines[0])?;
    let last_idx = lines.len() - 1;
    let mut details = Vec::with_capacity(last_idx - 1);
    for (idx, line) in lines[1..last_idx].iter().enumerate() {
        details.push(parse_detail(line, idx + 2, idx + 1)?);
    }
    let trailer = parse_trailer(lines[last_idx], lines.len())?;
    let (
        credit_total_cents,
        debit_total_cents,
        net_total_cents,
        credit_count,
        debit_count,
        withholding_total_cents,
    ) = verify_trailer_totals(&details, &trailer)?;
    Ok(AbaFile {
        header,
        details,
        credit_total_cents,
        debit_total_cents,
        net_total_cents,
        credit_count,
        debit_count,
        withholding_total_cents,
    })
}

fn check_schema_v1(doc: &Json, label: &str) -> Result<()> {
    if doc
        .get("schema_version")
        .and_then(Json::as_plain_int)
        .and_then(ToPrimitive::to_i64)
        != Some(SCHEMA_VERSION)
    {
        return Err(format!("{label} JSON requires schema_version 1"));
    }
    Ok(())
}

fn opt_nonempty_str(obj: &Json, key: &str, label: &str) -> Result<Option<String>> {
    match obj.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(v) => {
            let s = v
                .as_pystr()
                .and_then(pyjson::PyStr::to_utf8)
                .ok_or_else(|| format!("{label} field '{key}' must be a UTF-8 string"))?;
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err(format!("{label} field '{key}' must not be blank"));
            }
            Ok(Some(trimmed.to_string()))
        }
    }
}

fn resolve_baseline_key(entry: &Json, idx: usize) -> Result<String> {
    let label = format!("baseline supplier {idx}");
    let pk = opt_nonempty_str(entry, "payee_key", &label)?;
    let at = opt_nonempty_str(entry, "account_title", &label)?;
    match (pk, at) {
        (Some(p), None) => Ok(normalise_payee_key(&p)),
        (None, Some(a)) => Ok(normalise_payee_key(&a)),
        (Some(p), Some(a)) => {
            let np = normalise_payee_key(&p);
            if np != normalise_payee_key(&a) {
                return Err(format!(
                    "{label}: payee_key disagrees with normalised account_title"
                ));
            }
            Ok(np)
        }
        (None, None) => Err(format!("{label} missing 'payee_key' or 'account_title'")),
    }
}

fn resolve_baseline_tuple(entry: &Json, label: &str) -> Result<(Option<String>, Vec<String>)> {
    let raw_bsb = opt_nonempty_str(entry, "bsb", label)?;
    let raw_acct = opt_nonempty_str(entry, "account_number", label)?;
    match (raw_bsb, raw_acct) {
        (Some(b), Some(a)) => {
            let bsb = normalise_baseline_bsb(&b).map_err(|e| format!("{label}: {e}"))?;
            let acct = validate_account_str(&a, label)?;
            let hash = compute_bank_detail_sha256(&bsb, &acct);
            let compact_bsb = bsb.replace('-', "");
            Ok((Some(hash), vec![bsb, compact_bsb, acct]))
        }
        (None, None) => Ok((None, Vec::new())),
        _ => Err(format!(
            "{label}: bsb and account_number must be supplied together"
        )),
    }
}

fn resolve_supplier_ref(entry: &Json, label: &str) -> Result<Option<String>> {
    let sr = opt_nonempty_str(entry, "supplier_ref", label)?;
    let sid = opt_nonempty_str(entry, "supplier_id", label)?;
    match (sr, sid) {
        (Some(r), Some(i)) => {
            let nr = normalise_lodgement_ref(&r);
            if nr != normalise_lodgement_ref(&i) {
                return Err(format!("{label}: supplier_ref disagrees with supplier_id"));
            }
            Ok(Some(nr))
        }
        (Some(v), None) | (None, Some(v)) => Ok(Some(normalise_lodgement_ref(&v))),
        (None, None) => Ok(None),
    }
}

fn resolve_baseline_entry(entry: &Json, idx: usize) -> Result<BaselineEntry> {
    let label = format!("baseline supplier {idx}");
    let raw_hash = opt_nonempty_str(entry, "bank_detail_sha256", &label)?;
    if let Some(h) = raw_hash.as_deref()
        && !is_sha256_hex(h)
    {
        return Err(format!(
            "{label}: bank_detail_sha256 must be 64 lowercase hex characters"
        ));
    }
    let (tuple_hash, raw_tokens) = resolve_baseline_tuple(entry, &label)?;
    let bank_detail_sha256 = match (raw_hash, tuple_hash) {
        (Some(h), Some(t)) if h != t => {
            return Err(format!(
                "{label}: bank_detail_sha256 contradicts bsb and account_number"
            ));
        }
        (Some(h), _) | (None, Some(h)) => h,
        (None, None) => {
            return Err(format!(
                "{label} must provide bank_detail_sha256 or (bsb, account_number)"
            ));
        }
    };
    let supplier_ref = resolve_supplier_ref(entry, &label)?;
    let expected_lodgement_prefix = opt_nonempty_str(entry, "expected_lodgement_prefix", &label)?
        .map(|s| normalise_lodgement_ref(&s));
    Ok(BaselineEntry {
        bank_detail_sha256,
        supplier_ref,
        expected_lodgement_prefix,
        raw_tokens,
    })
}

fn parse_baseline(raw: &str) -> Result<BTreeMap<String, BaselineEntry>> {
    let doc = pyjson::loads(raw).map_err(|_| "invalid payment-check baseline JSON")?;
    check_schema_v1(&doc, "baseline")?;
    let suppliers = doc
        .get("suppliers")
        .and_then(Json::as_array)
        .ok_or("baseline JSON missing 'suppliers' array")?;
    let mut map = BTreeMap::new();
    for (idx, entry) in suppliers.iter().enumerate() {
        if entry.as_object().is_none() {
            return Err(format!("baseline supplier {idx} must be a JSON object"));
        }
        let key = resolve_baseline_key(entry, idx)?;
        let item = resolve_baseline_entry(entry, idx)?;
        if map.insert(key, item).is_some() {
            return Err(format!("baseline repeats payee_key at index {idx}"));
        }
    }
    Ok(map)
}

fn validate_practitioner(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 64
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn parse_two_digits(s: &str) -> Option<u32> {
    (s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

fn parse_tz_offset_secs(ts: &str, err_msg: &str) -> Result<i64> {
    let b = ts.as_bytes();
    if b.len() == 20 {
        return if b[19] == b'Z' {
            Ok(0)
        } else {
            Err(err_msg.to_string())
        };
    }
    let sign = match b[19] {
        b'+' => 1i64,
        b'-' => -1i64,
        _ => return Err(err_msg.to_string()),
    };
    if b[22] != b':' {
        return Err(err_msg.to_string());
    }
    let oh = parse_two_digits(&ts[20..22])
        .filter(|&h| h < 24)
        .ok_or_else(|| err_msg.to_string())?;
    let om = parse_two_digits(&ts[23..25])
        .filter(|&m| m < 60)
        .ok_or_else(|| err_msg.to_string())?;
    Ok(sign * (i64::from(oh) * 3600 + i64::from(om) * 60))
}

fn parse_iso8601_utc(ts: &str, field: &str, label: &str) -> Result<(isodate::Date, i64)> {
    let err_msg =
        format!("{label}: invalid ISO-8601 {field} (expected YYYY-MM-DDTHH:MM:SSZ or +/-HH:MM)");
    if !ts.is_ascii() {
        return Err(err_msg);
    }
    let b = ts.as_bytes();
    if !matches!(b.len(), 20 | 25) || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return Err(err_msg);
    }
    let date = isodate::date_fromisoformat(&ts[..10]).ok_or_else(|| err_msg.clone())?;
    let hh = parse_two_digits(&ts[11..13])
        .filter(|&h| h < 24)
        .ok_or_else(|| err_msg.clone())?;
    let mm = parse_two_digits(&ts[14..16])
        .filter(|&m| m < 60)
        .ok_or_else(|| err_msg.clone())?;
    let ss = parse_two_digits(&ts[17..19])
        .filter(|&s| s < 60)
        .ok_or_else(|| err_msg.clone())?;
    let offset_secs = parse_tz_offset_secs(ts, &err_msg)?;
    let day_secs = i64::from(isodate::ordinal(date)) * 86_400;
    let tod_secs = i64::from(hh) * 3600 + i64::from(mm) * 60 + i64::from(ss);
    Ok((date, day_secs + tod_secs - offset_secs))
}

fn str_or_empty(obj: &Json, key: &str, label: &str) -> Result<String> {
    match obj.get(key) {
        None | Some(Json::Null) => Ok(String::new()),
        Some(v) => v
            .as_pystr()
            .and_then(pyjson::PyStr::to_utf8)
            .map(|s| s.trim().to_string())
            .ok_or_else(|| format!("{label} field '{key}' must be a UTF-8 string")),
    }
}

fn parse_callback_item(
    item: &Json,
    idx: usize,
    seen_ids: &mut BTreeSet<String>,
) -> Result<CallbackEntry> {
    let label = format!("callback confirmation {idx}");
    if item.as_object().is_none() {
        return Err(format!("{label} must be a JSON object"));
    }
    let callback_id = opt_nonempty_str(item, "callback_id", &label)?
        .ok_or_else(|| format!("{label} missing 'callback_id'"))?;
    if !seen_ids.insert(callback_id.to_ascii_lowercase()) {
        return Err(format!("duplicate callback_id at confirmation {idx}"));
    }
    let revoked = item
        .get("revoked")
        .and_then(Json::as_bool)
        .ok_or_else(|| format!("{label} field 'revoked' must be a boolean"))?;
    let payee_raw = opt_nonempty_str(item, "payee_key", &label)?
        .ok_or_else(|| format!("{label} missing 'payee_key'"))?;
    let ts_raw = opt_nonempty_str(item, "timestamp", &label)?
        .ok_or_else(|| format!("{label} missing 'timestamp'"))?;
    let exp_raw = opt_nonempty_str(item, "expires_at", &label)?
        .ok_or_else(|| format!("{label} missing 'expires_at'"))?;
    let (_, timestamp_utc_secs) = parse_iso8601_utc(&ts_raw, "timestamp", &label)?;
    let (exp_date, expires_at_utc_secs) = parse_iso8601_utc(&exp_raw, "expires_at", &label)?;
    let practitioner = str_or_empty(item, "practitioner", &label)?;
    let metadata_valid = validate_practitioner(&practitioner);
    Ok(CallbackEntry {
        callback_id,
        payee_key: normalise_payee_key(&payee_raw),
        destination_tuple_sha256: str_or_empty(item, "destination_tuple_sha256", &label)?,
        batch_sha256: str_or_empty(item, "batch_sha256", &label)?,
        baseline_sha256: str_or_empty(item, "baseline_sha256", &label)?,
        practitioner,
        timestamp: ts_raw,
        timestamp_utc_secs,
        expires_at: exp_raw,
        expires_at_utc_secs,
        expires_at_date_ord: isodate::ordinal(exp_date),
        revoked,
        note: opt_nonempty_str(item, "note", &label)?,
        metadata_valid,
    })
}

fn parse_callbacks(raw: &str) -> Result<Vec<CallbackEntry>> {
    let doc = pyjson::loads(raw).map_err(|_| "invalid payment-check callbacks JSON")?;
    check_schema_v1(&doc, "callbacks")?;
    let items = doc
        .get("confirmations")
        .and_then(Json::as_array)
        .ok_or("callbacks JSON missing 'confirmations' array")?;
    let mut out = Vec::with_capacity(items.len());
    let mut seen_ids = BTreeSet::new();
    for (idx, item) in items.iter().enumerate() {
        out.push(parse_callback_item(item, idx, &mut seen_ids)?);
    }
    Ok(out)
}

fn classify_callback(
    cb: &CallbackEntry,
    detail: &AbaDetail,
    aba_sha256: &str,
    baseline_sha256: &str,
    batch_date_ord: i32,
) -> std::result::Result<(), (&'static str, u8)> {
    if cb.revoked {
        Err(("revoked", 6))
    } else if !cb.metadata_valid {
        Err(("invalid_metadata", 1))
    } else if cb.destination_tuple_sha256 != detail.destination_tuple_sha256 {
        Err(("hash_mismatch", 2))
    } else if cb.batch_sha256 != aba_sha256 {
        Err(("stale_batch_hash", 3))
    } else if cb.baseline_sha256 != baseline_sha256 {
        Err(("stale_baseline_hash", 4))
    } else if cb.expires_at_date_ord < batch_date_ord
        || cb.timestamp_utc_secs > cb.expires_at_utc_secs
    {
        Err(("expired_callback", 5))
    } else {
        Ok(())
    }
}

fn match_callback<'a>(
    detail: &AbaDetail,
    ctx: &EvalCtx<'a>,
) -> (&'static str, Option<&'a CallbackEntry>) {
    let mut best: Option<(&'static str, u8)> = None;
    for cb in ctx
        .callbacks
        .iter()
        .filter(|c| c.payee_key == detail.payee_key)
    {
        match classify_callback(
            cb,
            detail,
            ctx.aba_sha256,
            ctx.baseline_sha256,
            ctx.batch_date_ord,
        ) {
            Ok(()) => return ("verified", Some(cb)),
            Err((label, rank)) if best.is_none_or(|(_, r)| rank > r) => {
                best = Some((label, rank));
            }
            Err(_) => {}
        }
    }
    (best.map_or("none", |(label, _)| label), None)
}

fn lodgement_matches_ref(norm_lodg: &str, expected_ref: &str) -> bool {
    let mut pos = 0usize;
    while let Some(rel) = norm_lodg[pos..].find(expected_ref) {
        let start = pos + rel;
        let end = start + expected_ref.len();
        if has_alnum_boundary(norm_lodg, start, end) {
            return true;
        }
        let step = norm_lodg[start..].chars().next().map_or(1, char::len_utf8);
        pos = start + step;
    }
    false
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum IdentityCheck {
    IndependentRefVerified,
    MutableTitleOnly,
    IdentityMismatch,
}

fn check_baseline_identity(entry: &BaselineEntry, lodgement_ref: &str) -> IdentityCheck {
    if entry.supplier_ref.is_none() && entry.expected_lodgement_prefix.is_none() {
        return IdentityCheck::MutableTitleOnly;
    }
    let norm = normalise_lodgement_ref(lodgement_ref);
    let ref_ok = entry
        .supplier_ref
        .as_deref()
        .is_none_or(|r| lodgement_matches_ref(&norm, r));
    let prefix_ok = entry
        .expected_lodgement_prefix
        .as_deref()
        .is_none_or(|p| norm.starts_with(p));
    if ref_ok && prefix_ok {
        IdentityCheck::IndependentRefVerified
    } else {
        IdentityCheck::IdentityMismatch
    }
}

struct EvalCtx<'a> {
    baseline: &'a BTreeMap<String, BaselineEntry>,
    callbacks: &'a [CallbackEntry],
    aba_sha256: &'a str,
    baseline_sha256: &'a str,
    batch_date_ord: i32,
    secrets: &'a [String],
}

fn hold_reason(baseline_status: &str, cb_status: &str) -> String {
    if baseline_status == "absent_from_baseline" {
        format!("Payee is absent from verified baseline (callback: {cb_status}); fail-closed hold.")
    } else {
        format!(
            "Payee BSB or account differs from verified baseline (callback: {cb_status}); hold active."
        )
    }
}

fn plain_eval(
    detail: AbaDetail,
    gate_status: GateStatus,
    baseline_status: &'static str,
    identity_status: &'static str,
    identity_warning: Option<&'static str>,
    callback_status: &'static str,
    reason: String,
) -> RecordEvaluation {
    RecordEvaluation {
        detail,
        gate_status,
        baseline_status,
        identity_status,
        identity_warning,
        callback_status,
        callback_id: None,
        practitioner: None,
        timestamp: None,
        expires_at: None,
        callback_note: None,
        reason,
    }
}

fn evaluate_hold_or_callback(
    detail: AbaDetail,
    baseline_status: &'static str,
    identity_status: &'static str,
    identity_warning: Option<&'static str>,
    ctx: &EvalCtx<'_>,
) -> RecordEvaluation {
    let (cb_status, cb_hit) = match_callback(&detail, ctx);
    if let Some(cb) = cb_hit {
        let cb_id = scrub_text(&cb.callback_id, ctx.secrets);
        let prac = scrub_text(&cb.practitioner, ctx.secrets);
        let note = cb.note.as_deref().map(|n| scrub_text(n, ctx.secrets));
        return RecordEvaluation {
            detail,
            gate_status: GateStatus::CallbackVerified,
            baseline_status,
            identity_status,
            identity_warning,
            callback_status: cb_status,
            reason: format!(
                "Bank-detail change ({baseline_status}) confirmed by callback attestation (callback_id '{cb_id}', practitioner '{prac}', {}, expires {}). {CALLBACK_ATTESTATION_NOTICE}",
                cb.timestamp, cb.expires_at
            ),
            callback_id: Some(cb_id),
            practitioner: Some(prac),
            timestamp: Some(cb.timestamp.clone()),
            expires_at: Some(cb.expires_at.clone()),
            callback_note: note,
        };
    }
    plain_eval(
        detail,
        GateStatus::HoldBankDetailChange,
        baseline_status,
        identity_status,
        identity_warning,
        cb_status,
        hold_reason(baseline_status, cb_status),
    )
}

fn evaluate_record(detail: AbaDetail, ctx: &EvalCtx<'_>) -> RecordEvaluation {
    let Some(entry) = ctx.baseline.get(&detail.payee_key) else {
        return evaluate_hold_or_callback(
            detail,
            "absent_from_baseline",
            "unverified_payee",
            None,
            ctx,
        );
    };
    let (identity_status, identity_warning) = match check_baseline_identity(
        entry,
        &detail.lodgement_ref,
    ) {
        IdentityCheck::IndependentRefVerified => ("verified_supplier_ref", None),
        IdentityCheck::MutableTitleOnly => {
            ("mutable_account_title_only", Some(MUTABLE_TITLE_WARNING))
        }
        IdentityCheck::IdentityMismatch => {
            return plain_eval(
                detail,
                GateStatus::HoldBankDetailChange,
                "supplier_identity_mismatch",
                "supplier_identity_mismatch",
                None,
                "none",
                format!(
                    "{CODE_SUPPLIER_IDENTITY_MISMATCH}: ABA lodgement reference does not match baseline supplier reference; hold active."
                ),
            );
        }
    };
    if entry.bank_detail_sha256 == detail.bank_detail_sha256 {
        return plain_eval(
            detail,
            GateStatus::VerifiedBaseline,
            "matched",
            identity_status,
            identity_warning,
            "none",
            "Destination BSB and account matched verified supplier baseline.".into(),
        );
    }
    evaluate_hold_or_callback(
        detail,
        "bank_detail_mismatch",
        identity_status,
        identity_warning,
        ctx,
    )
}

fn normalise_lodgement_ref(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn collect_exact_duplicates(
    details: &[AbaDetail],
    secrets: &[String],
    flags: &mut Vec<DuplicateFlag>,
) -> BTreeSet<Vec<usize>> {
    let mut exact_groups: BTreeMap<(bool, &str, &str, i64, String), Vec<&AbaDetail>> =
        BTreeMap::new();
    for d in details {
        exact_groups
            .entry((
                d.is_credit,
                &d.bsb,
                &d.account_number,
                d.amount_cents,
                normalise_lodgement_ref(&d.lodgement_ref),
            ))
            .or_default()
            .push(d);
    }
    let mut exact_sets = BTreeSet::new();
    for ((_, _, _, amt, _), group) in exact_groups.into_iter().filter(|(_, g)| g.len() >= 2) {
        let indices: Vec<usize> = group.iter().map(|d| d.record_index).collect();
        exact_sets.insert(indices.clone());
        flags.push(DuplicateFlag {
            code: CODE_DUPLICATE_PAYMENT,
            duplicate_kind: "exact_destination_amount_ref",
            line_numbers: group.iter().map(|d| d.line_number).collect(),
            record_indices: indices,
            payee_key: scrub_text(&group[0].payee_key, secrets),
            amount_cents: amt,
            bank_detail_hashes: vec![group[0].bank_detail_sha256.clone()],
            reason: format!(
                "{} payment lines share identical destination bank details, amount ({}) and lodgement reference.",
                group.len(),
                format_cents(amt)
            ),
        });
    }
    exact_sets
}

fn collect_supplier_duplicates(
    details: &[AbaDetail],
    secrets: &[String],
    exact_sets: &BTreeSet<Vec<usize>>,
    flags: &mut Vec<DuplicateFlag>,
) {
    let mut supplier_groups: BTreeMap<(bool, &str, i64), Vec<&AbaDetail>> = BTreeMap::new();
    for d in details {
        supplier_groups
            .entry((d.is_credit, &d.payee_key, d.amount_cents))
            .or_default()
            .push(d);
    }
    for ((_, payee, amt), group) in supplier_groups.into_iter().filter(|(_, g)| g.len() >= 2) {
        let indices: Vec<usize> = group.iter().map(|d| d.record_index).collect();
        if exact_sets.contains(&indices) {
            continue;
        }
        let hashes: BTreeSet<String> = group.iter().map(|d| d.bank_detail_sha256.clone()).collect();
        flags.push(DuplicateFlag {
            code: CODE_DUPLICATE_SUPPLIER_AMOUNT,
            duplicate_kind: "same_supplier_amount",
            line_numbers: group.iter().map(|d| d.line_number).collect(),
            record_indices: indices,
            payee_key: scrub_text(payee, secrets),
            amount_cents: amt,
            bank_detail_hashes: hashes.into_iter().collect(),
            reason: format!(
                "{} payment lines target the same supplier for the exact same amount ({}).",
                group.len(),
                format_cents(amt)
            ),
        });
    }
}

fn detect_duplicates(details: &[AbaDetail], secrets: &[String]) -> Vec<DuplicateFlag> {
    let mut flags = Vec::new();
    let exact_sets = collect_exact_duplicates(details, secrets, &mut flags);
    collect_supplier_duplicates(details, secrets, &exact_sets, &mut flags);
    flags
}

fn set_record_callback_fields(obj: &mut Json, ev: &RecordEvaluation) {
    obj.set("gate_status", Json::str(ev.gate_status.as_str()));
    obj.set("baseline_status", Json::str(ev.baseline_status));
    obj.set("identity_status", Json::str(ev.identity_status));
    obj.set("callback_status", Json::str(ev.callback_status));
    obj.set(
        "callback_id",
        ev.callback_id.as_deref().map_or(Json::Null, Json::str),
    );
    obj.set(
        "callback_practitioner",
        ev.practitioner.as_deref().map_or(Json::Null, Json::str),
    );
    obj.set(
        "callback_timestamp",
        ev.timestamp.as_deref().map_or(Json::Null, Json::str),
    );
    obj.set(
        "callback_expires_at",
        ev.expires_at.as_deref().map_or(Json::Null, Json::str),
    );
    if let Some(note) = &ev.callback_note {
        obj.set("callback_note", Json::str(note));
    }
    if let Some(warn) = ev.identity_warning {
        obj.set("identity_notice", Json::str(warn));
    }
    if ev.gate_status == GateStatus::CallbackVerified {
        obj.set("attestation_notice", Json::str(CALLBACK_ATTESTATION_NOTICE));
    }
}

fn record_to_json(ev: &RecordEvaluation, secrets: &[String]) -> Json {
    let d = &ev.detail;
    let dir = if d.is_credit { "credit" } else { "debit" };
    let mut obj = Json::object([
        ("line_number", Json::int(d.line_number as i64)),
        ("record_index", Json::int(d.record_index as i64)),
        ("transaction_code", Json::str(&d.tx_code)),
        ("direction", Json::str(dir)),
        ("indicator", Json::str(&d.indicator)),
        ("amount_cents", Json::int(d.amount_cents)),
        ("amount_formatted", Json::str(&format_cents(d.amount_cents))),
        ("payee_key", Json::str(&scrub_text(&d.payee_key, secrets))),
        (
            "account_title",
            Json::str(&scrub_text(&d.account_title, secrets)),
        ),
        ("bsb_masked", Json::str(mask_bsb())),
        (
            "account_masked",
            Json::str(&mask_account(&d.account_number)),
        ),
        ("bank_detail_sha256", Json::str(&d.bank_detail_sha256)),
        (
            "destination_tuple_sha256",
            Json::str(&d.destination_tuple_sha256),
        ),
        (
            "lodgement_ref",
            Json::str(&scrub_text(&d.lodgement_ref, secrets)),
        ),
        ("trace_bsb_masked", Json::str(mask_bsb())),
        (
            "trace_account_masked",
            Json::str(&mask_account(&d.trace_account)),
        ),
        (
            "trace_bank_detail_sha256",
            Json::str(&d.trace_bank_detail_sha256),
        ),
        ("remitter", Json::str(&scrub_text(&d.remitter, secrets))),
        ("withholding_tax_cents", Json::int(d.withholding_tax_cents)),
    ]);
    set_record_callback_fields(&mut obj, ev);
    obj
}

fn push_gate_finding(ev: &RecordEvaluation, secrets: &[String], out: &mut Vec<Json>) {
    if ev.gate_status == GateStatus::VerifiedBaseline {
        return;
    }
    let d = &ev.detail;
    let (code, severity) = if ev.gate_status == GateStatus::HoldBankDetailChange {
        (CODE_HOLD_BANK_DETAIL_CHANGE, "HOLD")
    } else {
        (CODE_CALLBACK_VERIFIED, "REVIEW")
    };
    let mut obj = Json::object([
        ("code", Json::str(code)),
        ("severity", Json::str(severity)),
        ("line_number", Json::int(d.line_number as i64)),
        ("record_index", Json::int(d.record_index as i64)),
        ("payee_key", Json::str(&scrub_text(&d.payee_key, secrets))),
        ("bsb_masked", Json::str(mask_bsb())),
        (
            "account_masked",
            Json::str(&mask_account(&d.account_number)),
        ),
        ("bank_detail_sha256", Json::str(&d.bank_detail_sha256)),
        (
            "destination_tuple_sha256",
            Json::str(&d.destination_tuple_sha256),
        ),
        ("baseline_status", Json::str(ev.baseline_status)),
        ("identity_status", Json::str(ev.identity_status)),
        ("callback_status", Json::str(ev.callback_status)),
        ("reason", Json::str(&ev.reason)),
    ]);
    if ev.baseline_status == "supplier_identity_mismatch" {
        obj.set("subcode", Json::str(CODE_SUPPLIER_IDENTITY_MISMATCH));
    }
    if let Some(id) = &ev.callback_id {
        obj.set("callback_id", Json::str(id));
    }
    if let Some(p) = &ev.practitioner {
        obj.set("practitioner", Json::str(p));
    }
    if let Some(ts) = &ev.timestamp {
        obj.set("timestamp", Json::str(ts));
    }
    if let Some(exp) = &ev.expires_at {
        obj.set("expires_at", Json::str(exp));
    }
    if ev.gate_status == GateStatus::CallbackVerified {
        obj.set("attestation_notice", Json::str(CALLBACK_ATTESTATION_NOTICE));
    }
    out.push(obj);
}

fn push_dup_finding(dup: &DuplicateFlag, out: &mut Vec<Json>) {
    let idx_arr = dup.record_indices.iter().map(|&i| Json::int(i as i64));
    let line_arr = dup.line_numbers.iter().map(|&i| Json::int(i as i64));
    let hash_arr = dup.bank_detail_hashes.iter().map(|h| Json::str(h));
    out.push(Json::object([
        ("code", Json::str(dup.code)),
        ("severity", Json::str("REVIEW")),
        ("duplicate_kind", Json::str(dup.duplicate_kind)),
        ("record_indices", Json::Array(idx_arr.collect())),
        ("line_numbers", Json::Array(line_arr.collect())),
        ("payee_key", Json::str(&dup.payee_key)),
        ("amount_cents", Json::int(dup.amount_cents)),
        (
            "amount_formatted",
            Json::str(&format_cents(dup.amount_cents)),
        ),
        ("bank_detail_hashes", Json::Array(hash_arr.collect())),
        ("reason", Json::str(&dup.reason)),
    ]));
}

fn build_findings(
    evals: &[RecordEvaluation],
    dups: &[DuplicateFlag],
    secrets: &[String],
) -> Vec<Json> {
    let mut out = Vec::new();
    for ev in evals {
        push_gate_finding(ev, secrets, &mut out);
    }
    for dup in dups {
        push_dup_finding(dup, &mut out);
    }
    out
}

fn header_to_json(h: &AbaHeader, secrets: &[String]) -> Json {
    Json::object([
        ("reel_sequence", Json::str(&h.reel_sequence)),
        ("financial_institution", Json::str(&h.financial_institution)),
        ("user_name", Json::str(&scrub_text(&h.user_name, secrets))),
        ("user_id", Json::str(&h.user_id)),
        (
            "description",
            Json::str(&scrub_text(&h.description, secrets)),
        ),
        (
            "processing_date_ddmmyy",
            Json::str(&h.processing_date_ddmmyy),
        ),
        ("processing_date_iso", Json::str(&h.processing_date_iso)),
    ])
}

fn totals_to_json(aba: &AbaFile) -> Json {
    Json::object([
        ("detail_record_count", Json::int(aba.details.len() as i64)),
        ("credit_record_count", Json::int(aba.credit_count as i64)),
        ("debit_record_count", Json::int(aba.debit_count as i64)),
        ("credit_total_cents", Json::int(aba.credit_total_cents)),
        ("debit_total_cents", Json::int(aba.debit_total_cents)),
        ("net_total_cents", Json::int(aba.net_total_cents)),
        (
            "withholding_tax_total_cents",
            Json::int(aba.withholding_total_cents),
        ),
        (
            "credit_total_formatted",
            Json::str(&format_cents(aba.credit_total_cents)),
        ),
        (
            "debit_total_formatted",
            Json::str(&format_cents(aba.debit_total_cents)),
        ),
        (
            "net_total_formatted",
            Json::str(&format_cents(aba.net_total_cents)),
        ),
        ("trailer_verified", Json::Bool(true)),
    ])
}

fn build_summary(evals: &[RecordEvaluation], dups: &[DuplicateFlag]) -> (Json, bool, bool) {
    let count_gate = |g: GateStatus| evals.iter().filter(|e| e.gate_status == g).count();
    let matched = count_gate(GateStatus::VerifiedBaseline);
    let holds = count_gate(GateStatus::HoldBankDetailChange);
    let verified = count_gate(GateStatus::CallbackVerified);
    let dup_exact = dups
        .iter()
        .filter(|d| d.code == CODE_DUPLICATE_PAYMENT)
        .count();
    let dup_supp = dups
        .iter()
        .filter(|d| d.code == CODE_DUPLICATE_SUPPLIER_AMOUNT)
        .count();
    let mutable_warnings = evals
        .iter()
        .filter(|e| e.identity_warning.is_some())
        .count();
    let summary = Json::object([
        ("total_records", Json::int(evals.len() as i64)),
        ("matched_baseline_count", Json::int(matched as i64)),
        ("hold_bank_detail_change_count", Json::int(holds as i64)),
        ("callback_verified_count", Json::int(verified as i64)),
        ("duplicate_payment_flag_count", Json::int(dup_exact as i64)),
        (
            "duplicate_supplier_amount_flag_count",
            Json::int(dup_supp as i64),
        ),
        (
            "mutable_title_warning_count",
            Json::int(mutable_warnings as i64),
        ),
    ]);
    (summary, holds > 0, verified > 0 || !dups.is_empty())
}

fn build_warnings_json(evals: &[RecordEvaluation]) -> Json {
    let lines: Vec<Json> = evals
        .iter()
        .filter(|e| e.identity_warning.is_some())
        .map(|e| Json::int(e.detail.line_number as i64))
        .collect();
    if lines.is_empty() {
        return Json::Array(Vec::new());
    }
    Json::Array(vec![Json::object([
        ("code", Json::str("MUTABLE_ACCOUNT_TITLE_WARNING")),
        ("count", Json::int(lines.len() as i64)),
        ("line_numbers", Json::Array(lines)),
        ("notice", Json::str(MUTABLE_TITLE_WARNING)),
    ])])
}

fn md_escape(text: &str) -> String {
    text.replace('|', "\\|").replace('`', "'")
}

struct ReportMeta<'a> {
    status: &'a str,
    hold_active: bool,
    aba_sha256: &'a str,
    baseline_sha256: &'a str,
    callbacks_sha256: Option<&'a str>,
    result_sha256: &'a str,
}

fn render_markdown(
    meta: &ReportMeta<'_>,
    aba: &AbaFile,
    evals: &[RecordEvaluation],
    dups: &[DuplicateFlag],
    secrets: &[String],
) -> String {
    let mut md = String::new();
    let _ = writeln!(md, "# ABA Payment Check Workpaper\n");
    let _ = writeln!(
        md,
        "**Overall status: {} | Hold active: {}**\n",
        meta.status, meta.hold_active
    );
    let _ = writeln!(md, "{REVIEW_NOTICE}\n");
    let _ = writeln!(md, "## Scope and Evidence Digests\n");
    let _ = writeln!(
        md,
        "- Institution: `{}` | Reel: `{}` | User ID: `{}` | Processing date: `{}`",
        aba.header.financial_institution,
        aba.header.reel_sequence,
        aba.header.user_id,
        aba.header.processing_date_iso
    );
    let _ = writeln!(
        md,
        "- Detail records: `{}` (`{}` credits {}, `{}` debits {}, net {})",
        aba.details.len(),
        aba.credit_count,
        format_cents(aba.credit_total_cents),
        aba.debit_count,
        format_cents(aba.debit_total_cents),
        format_cents(aba.net_total_cents)
    );
    let _ = writeln!(
        md,
        "- ABA SHA-256: `{}`\n- Baseline SHA-256: `{}`\n- Callbacks SHA-256: `{}`\n- Result SHA-256: `{}`",
        meta.aba_sha256,
        meta.baseline_sha256,
        meta.callbacks_sha256.unwrap_or("none"),
        meta.result_sha256
    );
    let _ = writeln!(md, "- Integrity scope: {DIGEST_SCOPE_NOTICE}\n");
    render_md_warnings(&mut md, evals);
    render_md_table(&mut md, evals, secrets);
    render_md_findings(&mut md, evals, dups, secrets);
    md
}

fn render_md_warnings(md: &mut String, evals: &[RecordEvaluation]) {
    let lines: Vec<String> = evals
        .iter()
        .filter(|e| e.identity_warning.is_some())
        .map(|e| e.detail.line_number.to_string())
        .collect();
    if lines.is_empty() {
        return;
    }
    let _ = writeln!(md, "## Supplier Identity Warnings\n");
    let _ = writeln!(
        md,
        "- `MUTABLE_ACCOUNT_TITLE_WARNING` (lines {}): {MUTABLE_TITLE_WARNING}\n",
        lines.join(", ")
    );
}

fn render_md_table(md: &mut String, evals: &[RecordEvaluation], secrets: &[String]) {
    let _ = writeln!(md, "## Payment Detail Verification\n");
    let _ = writeln!(
        md,
        "| Line | Payee | Masked Bank | Amount | Code | Baseline | Gate Status | Bank Detail SHA-256 |"
    );
    let _ = writeln!(md, "| --- | --- | --- | ---: | --- | --- | --- | --- |");
    for ev in evals {
        let d = &ev.detail;
        let _ = writeln!(
            md,
            "| {} | `{}` | `{} {}` | {} | `{}` | `{}` | `{}` | `{}` |",
            d.line_number,
            md_escape(&scrub_text(&d.payee_key, secrets)),
            mask_bsb(),
            mask_account(&d.account_number),
            format_cents(d.amount_cents),
            d.tx_code,
            ev.baseline_status,
            ev.gate_status.as_str(),
            d.bank_detail_sha256
        );
    }
    let _ = writeln!(md);
}

fn render_md_findings(
    md: &mut String,
    evals: &[RecordEvaluation],
    dups: &[DuplicateFlag],
    secrets: &[String],
) {
    let _ = writeln!(md, "## Findings and Review Flags\n");
    let mut any = false;
    for ev in evals {
        if ev.gate_status != GateStatus::VerifiedBaseline {
            any = true;
            let _ = writeln!(
                md,
                "- `{}` (line {}, `{}`): {}",
                ev.gate_status.as_str(),
                ev.detail.line_number,
                md_escape(&scrub_text(&ev.detail.payee_key, secrets)),
                ev.reason
            );
        }
    }
    for dup in dups {
        any = true;
        let _ = writeln!(
            md,
            "- `{}` (lines {:?}, `{}`): {}",
            dup.code,
            dup.line_numbers,
            md_escape(&dup.payee_key),
            dup.reason
        );
    }
    if !any {
        let _ = writeln!(
            md,
            "None. All payment detail records matched verified baseline accounts with intact Type 7 control totals and zero duplicate payment flags."
        );
    }
}

struct OutputParts<'a> {
    status: &'a str,
    hold_active: bool,
    aba_sha256: &'a str,
    baseline_sha256: &'a str,
    callbacks_sha256: Option<&'a str>,
    header_json: Json,
    totals_json: Json,
    summary_json: Json,
    warnings_json: Json,
    records_json: Json,
    findings_json: Json,
}

fn build_output_json(parts: OutputParts<'_>, result_sha256: &str) -> Json {
    let cb_json = parts.callbacks_sha256.map_or(Json::Null, Json::str);
    Json::object([
        ("schema_version", Json::int(SCHEMA_VERSION)),
        ("status", Json::str(parts.status)),
        ("hold_active", Json::Bool(parts.hold_active)),
        ("review_notice", Json::str(REVIEW_NOTICE)),
        ("digest_scope_notice", Json::str(DIGEST_SCOPE_NOTICE)),
        ("aba_sha256", Json::str(parts.aba_sha256)),
        ("baseline_sha256", Json::str(parts.baseline_sha256)),
        ("callbacks_sha256", cb_json),
        ("result_sha256", Json::str(result_sha256)),
        ("header", parts.header_json),
        ("totals", parts.totals_json),
        ("summary", parts.summary_json),
        ("warnings", parts.warnings_json),
        ("records", parts.records_json),
        ("findings", parts.findings_json),
    ])
}

fn compute_result_sha256(parts: &OutputParts<'_>) -> String {
    let cb_json = parts.callbacks_sha256.map_or(Json::Null, Json::str);
    let core = Json::object([
        ("status", Json::str(parts.status)),
        ("hold_active", Json::Bool(parts.hold_active)),
        ("aba_sha256", Json::str(parts.aba_sha256)),
        ("baseline_sha256", Json::str(parts.baseline_sha256)),
        ("callbacks_sha256", cb_json),
        ("summary", parts.summary_json.clone()),
        ("totals", parts.totals_json.clone()),
        ("warnings", parts.warnings_json.clone()),
        ("records", parts.records_json.clone()),
        ("findings", parts.findings_json.clone()),
    ]);
    crate::sha256(pyjson::dumps(&core, true).as_bytes())
}

fn assemble_output(
    aba_sha256: &str,
    baseline_sha256: &str,
    callbacks_sha256: Option<&str>,
    aba: &AbaFile,
    evals: &[RecordEvaluation],
    dups: &[DuplicateFlag],
    secrets: &[String],
) -> PaymentCheckOutput {
    let (summary_json, hold_active, has_review) = build_summary(evals, dups);
    let status = if hold_active {
        "BLOCKED"
    } else if has_review {
        "REVIEW"
    } else {
        "PASS"
    };
    let parts = OutputParts {
        status,
        hold_active,
        aba_sha256,
        baseline_sha256,
        callbacks_sha256,
        header_json: header_to_json(&aba.header, secrets),
        totals_json: totals_to_json(aba),
        summary_json,
        warnings_json: build_warnings_json(evals),
        records_json: Json::Array(evals.iter().map(|e| record_to_json(e, secrets)).collect()),
        findings_json: Json::Array(build_findings(evals, dups, secrets)),
    };
    let result_sha256 = compute_result_sha256(&parts);
    let meta = ReportMeta {
        status,
        hold_active,
        aba_sha256,
        baseline_sha256,
        callbacks_sha256,
        result_sha256: &result_sha256,
    };
    let markdown = render_markdown(&meta, aba, evals, dups, secrets);
    PaymentCheckOutput {
        json: build_output_json(parts, &result_sha256),
        markdown,
    }
}

pub fn run_from_strs(
    aba_raw: &str,
    baseline_raw: &str,
    callbacks_raw: Option<&str>,
) -> Result<PaymentCheckOutput> {
    redact::begin();
    let aba = parse_aba(aba_raw)?;
    let baseline = parse_baseline(baseline_raw)?;
    let callbacks = callbacks_raw
        .map(parse_callbacks)
        .transpose()?
        .unwrap_or_default();
    let aba_sha256 = crate::sha256(aba_raw.as_bytes());
    let baseline_sha256 = crate::sha256(baseline_raw.as_bytes());
    let callbacks_sha256 = callbacks_raw.map(|s| crate::sha256(s.as_bytes()));
    let secrets = collect_sensitive_tokens(&aba, &baseline);
    let ctx = EvalCtx {
        baseline: &baseline,
        callbacks: &callbacks,
        aba_sha256: &aba_sha256,
        baseline_sha256: &baseline_sha256,
        batch_date_ord: isodate::ordinal(aba.header.processing_date),
        secrets: &secrets,
    };
    let evals: Vec<RecordEvaluation> = aba
        .details
        .iter()
        .cloned()
        .map(|d| evaluate_record(d, &ctx))
        .collect();
    let dups = detect_duplicates(&aba.details, &secrets);
    Ok(assemble_output(
        &aba_sha256,
        &baseline_sha256,
        callbacks_sha256.as_deref(),
        &aba,
        &evals,
        &dups,
        &secrets,
    ))
}

pub fn run_file(
    aba_path: &Path,
    baseline_path: &Path,
    callbacks_path: Option<&Path>,
    out_json: Option<&Path>,
    out_md: Option<&Path>,
) -> Result<PaymentCheckOutput> {
    let aba_raw = read_input_no_follow(aba_path)?;
    let baseline_raw = read_input_no_follow(baseline_path)?;
    let callbacks_raw = callbacks_path.map(read_input_no_follow).transpose()?;
    let (json_dest, md_dest) = resolve_output_paths(aba_path, out_json, out_md)?;
    let _ = resolve_output_paths(baseline_path, out_json, out_md)?;
    if let Some(cb_path) = callbacks_path {
        let _ = resolve_output_paths(cb_path, out_json, out_md)?;
    }
    let output = run_from_strs(&aba_raw, &baseline_raw, callbacks_raw.as_deref())?;
    if let Some(dest) = &json_dest {
        write_atomic(
            dest,
            &(pyjson::pretty(&output.json) + "\n"),
            "payment-check JSON workpaper",
        )?;
    }
    if let Some(dest) = &md_dest {
        write_atomic(dest, &output.markdown, "payment-check Markdown workpaper")?;
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::fs;

    fn syn_bsb(p1: &str, p2: &str) -> String {
        format!("{p1}-{p2}")
    }

    fn syn_acct(p1: &str, p2: &str) -> String {
        format!("{p1}{p2}")
    }

    fn hdr_line(date_ddmmyy: &str) -> String {
        let s = format!(
            "0{:17}01WBC{:7}{:<26}301500{:<12}{date_ddmmyy}{:40}",
            "", "", "VARROCK VENTURES PTY LTD", "SUPPLIERS", ""
        );
        assert_eq!(s.len(), 120);
        s
    }

    fn dtl_line(
        dest: (&str, &str),
        flags: (&str, &str),
        cents: u64,
        title: &str,
        lodg: &str,
        trace: (&str, &str),
    ) -> String {
        let s = format!(
            "1{}{:>9}{}{}{cents:010}{title:<32}{lodg:<18}{}{:>9}{:<16}00000000",
            dest.0, dest.1, flags.0, flags.1, trace.0, trace.1, "VARROCK VENTURES"
        );
        assert_eq!(s.len(), 120);
        s
    }

    fn trl_line(net: u64, cr: u64, dr: u64, cnt: usize) -> String {
        let s = format!(
            "7999-999{:12}{net:010}{cr:010}{dr:010}{:24}{cnt:06}{:40}",
            "", "", ""
        );
        assert_eq!(s.len(), 120);
        s
    }

    fn sample_aba() -> (String, String, String, String, String) {
        let b1 = syn_bsb("062", "000");
        let a1 = syn_acct("100", "200300");
        let tb = syn_bsb("032", "001");
        let ta = syn_acct("990", "880770");
        let aba = [
            hdr_line("091226"),
            dtl_line(
                (&b1, &a1),
                (" ", "50"),
                125_000,
                "LUMBRIDGE CIVIL PTY LTD",
                "INV-1042",
                (&tb, &ta),
            ),
            trl_line(125_000, 125_000, 0, 1),
        ]
        .join("\n")
            + "\n";
        (aba, b1, a1, tb, ta)
    }

    fn mk_baseline_tuple(entries: &[(&str, &str, &str)]) -> String {
        let arr: Vec<Json> = entries
            .iter()
            .map(|(title, b, a)| {
                Json::object([
                    ("account_title", Json::str(title)),
                    ("bsb", Json::str(b)),
                    ("account_number", Json::str(a)),
                ])
            })
            .collect();
        pyjson::dumps(
            &Json::object([
                ("schema_version", Json::int(1)),
                ("suppliers", Json::Array(arr)),
            ]),
            true,
        )
    }

    fn mk_callbacks(items: Vec<Json>) -> String {
        pyjson::dumps(
            &Json::object([
                ("schema_version", Json::int(1)),
                ("confirmations", Json::Array(items)),
            ]),
            true,
        )
    }

    fn assert_no_raw_leaks(out: &PaymentCheckOutput, secrets: &[&str]) {
        let j = pyjson::pretty(&out.json);
        for s in secrets {
            assert!(!j.contains(s), "leaked secret in json");
            assert!(!out.markdown.contains(s), "leaked secret in markdown");
        }
    }

    #[test]
    fn clean_baseline_match_passes_with_zero_leaks() {
        let (aba, b1, a1, tb, ta) = sample_aba();
        let base = mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &b1, &a1)]);
        let out = run_from_strs(&aba, &base, None).unwrap();
        assert!(out.json.at("status").is_str("PASS"));
        assert_eq!(out.json.at("hold_active").as_bool(), Some(false));
        assert_eq!(
            out.json
                .at("summary")
                .at("mutable_title_warning_count")
                .as_plain_int(),
            Some(&1.into())
        );
        assert!(out.markdown.contains("## Supplier Identity Warnings"));
        assert!(out.markdown.contains("None. All payment detail records"));
        assert!(out.markdown.contains(DIGEST_SCOPE_NOTICE));
        assert_no_raw_leaks(&out, &[&b1, &a1, &tb, &ta, &b1.replace('-', "")]);
    }

    #[test]
    fn holds_on_mismatch_and_absent_payee_with_short_account_mask() {
        let (aba, b1, a1, tb, ta) = sample_aba();
        let (b2, a2) = (syn_bsb("082", "001"), syn_acct("42", "99"));
        let aba2 = [
            hdr_line("091226"),
            dtl_line(
                (&b1, &a1),
                ("N", "53"),
                50_000,
                "LUMBRIDGE CIVIL PTY LTD",
                "P1",
                (&tb, &ta),
            ),
            dtl_line(
                (&b2, &a2),
                (" ", "13"),
                10_000,
                "FALADOR FREIGHT",
                "A1",
                (&tb, &ta),
            ),
            trl_line(40_000, 50_000, 10_000, 2),
        ]
        .join("\r\n");
        let alt_h = compute_bank_detail_sha256(&syn_bsb("062", "009"), &a1);
        let sup = Json::object([
            ("payee_key", Json::str("lumbridge civil pty ltd")),
            ("bank_detail_sha256", Json::str(&alt_h)),
        ]);
        let base_json = pyjson::dumps(
            &Json::object([
                ("schema_version", Json::int(1)),
                ("suppliers", Json::Array(vec![sup])),
            ]),
            true,
        );
        let out = run_from_strs(&aba2, &base_json, None).unwrap();
        assert!(out.json.at("status").is_str("BLOCKED"));
        assert_eq!(out.json.at("hold_active").as_bool(), Some(true));
        let recs = out.json.at("records").as_array().unwrap();
        assert!(recs[0].at("account_masked").is_str("***300"));
        assert!(recs[1].at("account_masked").is_str("***"));
        assert_no_raw_leaks(&out, &[&b1, &a1, &b2, &a2, &tb, &ta]);
        assert!(
            run_from_strs(&aba, &mk_baseline_tuple(&[]), None)
                .unwrap()
                .json
                .at("status")
                .is_str("BLOCKED")
        );
    }

    fn cb_item(meta: (&str, &str, bool), times: (&str, &str), hashes: (&str, &str, &str)) -> Json {
        Json::object([
            ("callback_id", Json::str(meta.0)),
            ("payee_key", Json::str("lumbridge civil pty ltd")),
            ("destination_tuple_sha256", Json::str(hashes.0)),
            ("batch_sha256", Json::str(hashes.1)),
            ("baseline_sha256", Json::str(hashes.2)),
            ("practitioner", Json::str(meta.1)),
            ("timestamp", Json::str(times.0)),
            ("expires_at", Json::str(times.1)),
            ("revoked", Json::Bool(meta.2)),
        ])
    }

    #[test]
    fn callback_verification_downgrades_hold_and_invalidates_on_change() {
        let (aba, b1, a1, tb, ta) = sample_aba();
        let base = mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &syn_bsb("063", "000"), &a1)]);
        let tuple_sha = compute_destination_tuple_sha256(
            "lumbridge civil pty ltd",
            &b1,
            &a1,
            "LUMBRIDGE CIVIL PTY LTD",
        );
        let aba_sha = crate::sha256(aba.as_bytes());
        let base_sha = crate::sha256(base.as_bytes());
        let mut entry = cb_item(
            ("cb-lum-1", "prac_01", false),
            ("2026-12-09T10:00:00+11:00", "2026-12-10T10:00:00+11:00"),
            (&tuple_sha, &aba_sha, &base_sha),
        );
        entry.set("note", Json::str(&format!("phone check ref {b1} {a1}")));
        let ok_cb = mk_callbacks(vec![entry]);
        let res = run_from_strs(&aba, &base, Some(&ok_cb)).unwrap();
        assert!(res.json.at("status").is_str("REVIEW"));
        assert_eq!(res.json.at("hold_active").as_bool(), Some(false));
        let f0 = &res.json.at("findings").as_array().unwrap()[0];
        assert!(f0.at("code").is_str(CODE_CALLBACK_VERIFIED));
        assert!(
            f0.at("attestation_notice")
                .is_str(CALLBACK_ATTESTATION_NOTICE)
        );
        assert_no_raw_leaks(&res, &[&b1, &a1, &tb, &ta]);
        let tampered_aba = [
            hdr_line("091226"),
            dtl_line(
                (&b1, &a1),
                (" ", "50"),
                125_001,
                "LUMBRIDGE CIVIL PTY LTD",
                "INV-1042",
                (&tb, &ta),
            ),
            trl_line(125_001, 125_001, 0, 1),
        ]
        .join("\n")
            + "\n";
        let stale = run_from_strs(&tampered_aba, &base, Some(&ok_cb)).unwrap();
        assert!(stale.json.at("status").is_str("BLOCKED"));
        assert!(
            stale.json.at("records").as_array().unwrap()[0]
                .at("callback_status")
                .is_str("stale_batch_hash")
        );
    }

    fn assert_cb_cases(aba: &str, base: &str, cases: Vec<(Vec<Json>, &str)>) {
        for (cbs, expected) in cases {
            let out = run_from_strs(aba, base, Some(&mk_callbacks(cbs))).unwrap();
            assert!(
                out.json.at("records").as_array().unwrap()[0]
                    .at("callback_status")
                    .is_str(expected),
                "expected {expected}"
            );
        }
    }

    #[test]
    fn callback_rejects_bad_metadata_revoked_and_expired() {
        let (aba, b1, a1, _, _) = sample_aba();
        let base = mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &syn_bsb("063", "000"), &a1)]);
        let t = compute_destination_tuple_sha256(
            "lumbridge civil pty ltd",
            &b1,
            &a1,
            "LUMBRIDGE CIVIL PTY LTD",
        );
        let b = crate::sha256(aba.as_bytes());
        let bh = crate::sha256(base.as_bytes());
        let w = ("2026-12-09T10:00:00Z", "2026-12-10T10:00:00Z");
        let exp1 = ("2026-12-08T10:00:00Z", "2026-12-08T12:00:00Z");
        let exp2 = ("2026-12-11T10:00:00Z", "2026-12-10T10:00:00Z");
        assert_cb_cases(
            &aba,
            &base,
            vec![
                (
                    vec![cb_item(("c1", "", false), w, (&t, &b, &bh))],
                    "invalid_metadata",
                ),
                (
                    vec![cb_item(("c2", "p1", true), w, (&t, &b, &bh))],
                    "revoked",
                ),
                (
                    vec![cb_item(("c3", "p1", false), exp1, (&t, &b, &bh))],
                    "expired_callback",
                ),
                (
                    vec![cb_item(("c4", "p1", false), exp2, (&t, &b, &bh))],
                    "expired_callback",
                ),
            ],
        );
    }

    #[test]
    fn callback_rejects_stale_and_mismatched_hashes() {
        let (aba, b1, a1, _, _) = sample_aba();
        let base = mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &syn_bsb("063", "000"), &a1)]);
        let t = compute_destination_tuple_sha256(
            "lumbridge civil pty ltd",
            &b1,
            &a1,
            "LUMBRIDGE CIVIL PTY LTD",
        );
        let b = crate::sha256(aba.as_bytes());
        let bh = crate::sha256(base.as_bytes());
        let w = ("2026-12-09T10:00:00Z", "2026-12-10T10:00:00Z");
        let (z, f) = ("0".repeat(64), "f".repeat(64));
        assert_cb_cases(
            &aba,
            &base,
            vec![
                (
                    vec![cb_item(("c5", "p1", false), w, (&t, &b, &z))],
                    "stale_baseline_hash",
                ),
                (
                    vec![
                        cb_item(("c6", "p1", false), w, (&t, &f, &bh)),
                        cb_item(("c7", "p1", false), w, (&z, &b, &bh)),
                    ],
                    "stale_batch_hash",
                ),
                (
                    vec![cb_item(("c8", "p1", false), w, (&z, &b, &bh))],
                    "hash_mismatch",
                ),
            ],
        );
    }

    #[test]
    fn detects_exact_and_supplier_amount_duplicates() {
        let (b1, tb, ta) = (
            syn_bsb("062", "000"),
            syn_bsb("032", "001"),
            syn_acct("990", "880770"),
        );
        let (a1, a2) = (syn_acct("100", "200300"), syn_acct("100", "200399"));
        let r = |acct: &str, cents: u64, title: &str, lodg: &str| {
            dtl_line((&b1, acct), (" ", "50"), cents, title, lodg, (&tb, &ta))
        };
        let aba = [
            hdr_line("091226"),
            r(&a1, 50_000, "ALPHA SUPPLIES | LTD", "INV-1"),
            r(&a1, 50_000, "ALPHA SUPPLIES | LTD", "INV-1"),
            r(&a2, 75_000, "BETA`SERVICES", "INV-2"),
            r(&a2, 75_000, "BETA`SERVICES", "INV-3"),
            trl_line(250_000, 250_000, 0, 4),
        ]
        .join("\n");
        let base = mk_baseline_tuple(&[
            ("Alpha Supplies | Ltd", &b1, &a1),
            ("Beta`Services", &b1, &a2),
        ]);
        let out = run_from_strs(&aba, &base, None).unwrap();
        assert!(out.json.at("status").is_str("REVIEW"));
        let sum = out.json.at("summary");
        assert_eq!(
            sum.at("duplicate_payment_flag_count").as_plain_int(),
            Some(&1.into())
        );
        assert_eq!(
            sum.at("duplicate_supplier_amount_flag_count")
                .as_plain_int(),
            Some(&1.into())
        );
        assert!(out.markdown.contains("alpha supplies \\| ltd"));
        assert!(out.markdown.contains("beta'services"));
    }

    #[test]
    fn rejects_malformed_aba_header_and_shape() {
        let (aba, b1, a1, tb, ta) = sample_aba();
        let base = mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &b1, &a1)]);
        let d1 = dtl_line((&b1, &a1), (" ", "50"), 1, "A", "R", (&tb, &ta));
        let t1 = trl_line(1, 1, 0, 1);
        let bad_cases = [
            String::new(),
            "non-ascii \u{00e9}\n".repeat(3),
            format!("{}\n{}", hdr_line("091226"), trl_line(0, 0, 0, 0)),
            "0short\n".to_string(),
            format!("0\t{}\n{d1}\n{t1}", " ".repeat(118)),
            aba.replacen('0', "9", 1),
            format!(
                "0X{}01WBC{}U                         301500D           091226{}\n{d1}\n{t1}",
                " ".repeat(16),
                " ".repeat(7),
                " ".repeat(40)
            ),
            format!(
                "0{}01wb1{}U                         301500D           091226{}\n{d1}\n{t1}",
                " ".repeat(17),
                " ".repeat(7),
                " ".repeat(40)
            ),
            format!(
                "0{}01WBC{}                          301500            091226{}\n{d1}\n{t1}",
                " ".repeat(17),
                " ".repeat(7),
                " ".repeat(40)
            ),
            format!("{}\n{d1}\n{t1}", hdr_line("310226")),
            format!("{}\n{d1}\n{t1}", hdr_line("09122A")),
        ];
        for (i, bad) in bad_cases.iter().enumerate() {
            let err = run_from_strs(bad, &base, None).unwrap_err();
            assert!(!err.contains(&b1) && !err.contains(&a1), "{i}: {err}");
        }
    }

    #[test]
    fn rejects_malformed_aba_details_and_trailer() {
        let (_, b1, a1, tb, ta) = sample_aba();
        let base = mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &b1, &a1)]);
        let bad_bsb = syn_bsb("06A", "000");
        let h = hdr_line("091226");
        let d1 = dtl_line((&b1, &a1), (" ", "50"), 1, "A", "R", (&tb, &ta));
        let t1 = trl_line(1, 1, 0, 1);
        let bad_cases = [
            format!("{h}\n{}\n{t1}", d1.replacen('1', "2", 1)),
            format!(
                "{h}\n{}\n{t1}",
                dtl_line((&bad_bsb, &a1), (" ", "50"), 1, "A", "R", (&tb, &ta))
            ),
            format!(
                "{h}\n{}\n{t1}",
                dtl_line((&b1, "         "), (" ", "50"), 1, "A", "R", (&tb, &ta))
            ),
            format!(
                "{h}\n{}\n{t1}",
                dtl_line((&b1, &a1), ("Z", "50"), 1, "A", "R", (&tb, &ta))
            ),
            format!(
                "{h}\n{}\n{t1}",
                dtl_line((&b1, &a1), (" ", "99"), 1, "A", "R", (&tb, &ta))
            ),
            format!(
                "{h}\n{}\n{t1}",
                dtl_line((&b1, &a1), (" ", "50"), 1, "   ", "R", (&tb, &ta))
            ),
            format!(
                "{h}\n{}\n{t1}",
                dtl_line((&b1, &a1), (" ", "50"), 1, "A", "R", (&bad_bsb, &ta))
            ),
            format!("{h}\n{}\n{t1}", d1.replace("00000000", "0000000A")),
            format!("{h}\n{}\n{t1}", d1.replacen("0000000001", "000000000A", 1)),
            format!("{h}\n{d1}\n9{}", " ".repeat(119)),
            format!("{h}\n{d1}\n7000-000{:112}", ""),
            format!("{h}\n{d1}\n7999-999X{:111}", ""),
            format!("{h}\n{d1}\n{}", trl_line(2, 1, 0, 1)),
        ];
        for (i, bad) in bad_cases.iter().enumerate() {
            let err = run_from_strs(bad, &base, None).unwrap_err();
            assert!(
                !err.contains(&b1) && !err.contains(&a1) && !err.contains(&bad_bsb),
                "{i}: {err}"
            );
        }
    }

    #[test]
    fn accepts_compact_bsb_and_consistent_baseline_hash() {
        let (aba, b1, a1, _, _) = sample_aba();
        let compact_base =
            mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &b1.replace('-', ""), &a1)]);
        assert!(
            run_from_strs(&aba, &compact_base, None)
                .unwrap()
                .json
                .at("status")
                .is_str("PASS")
        );
        let h1 = compute_bank_detail_sha256(&b1, &a1);
        let sup = Json::object([
            ("payee_key", Json::str("lumbridge civil pty ltd")),
            ("account_title", Json::str("LUMBRIDGE CIVIL PTY LTD")),
            ("bsb", Json::str(&b1)),
            ("account_number", Json::str(&a1)),
            ("bank_detail_sha256", Json::str(&h1)),
        ]);
        let match_both = pyjson::dumps(
            &Json::object([
                ("schema_version", Json::int(1)),
                ("suppliers", Json::Array(vec![sup])),
            ]),
            true,
        );
        assert!(run_from_strs(&aba, &match_both, None).is_ok());
    }

    #[test]
    fn rejects_malformed_baseline_and_callback_schemas() {
        let (aba, b1, a1, _, _) = sample_aba();
        let h1 = compute_bank_detail_sha256(&b1, &a1);
        for bad_base in [
            "not json",
            r#"{"schema_version":2,"suppliers":[]}"#,
            r#"{"schema_version":1}"#,
            r#"{"schema_version":1,"suppliers":[1]}"#,
            r#"{"schema_version":1,"suppliers":[{"payee_key":1}]}"#,
            r#"{"schema_version":1,"suppliers":[{"payee_key":"   "}]}"#,
            r#"{"schema_version":1,"suppliers":[{}]}"#,
            r#"{"schema_version":1,"suppliers":[{"payee_key":"a","account_title":"b","bank_detail_sha256":"0"}]}"#,
            &format!(
                r#"{{"schema_version":1,"suppliers":[{{"payee_key":"a","bank_detail_sha256":"{}"}}]}}"#,
                "x".repeat(64)
            ),
            &format!(r#"{{"schema_version":1,"suppliers":[{{"payee_key":"a","bsb":"{b1}"}}]}}"#),
            r#"{"schema_version":1,"suppliers":[{"payee_key":"a"}]}"#,
            &format!(
                r#"{{"schema_version":1,"suppliers":[{{"payee_key":"a","bsb":"bad","account_number":"{a1}"}}]}}"#
            ),
            &format!(
                r#"{{"schema_version":1,"suppliers":[{{"payee_key":"a","bsb":"{b1}","account_number":"{a1}","bank_detail_sha256":"{}"}}]}}"#,
                "0".repeat(64)
            ),
            &format!(
                r#"{{"schema_version":1,"suppliers":[{{"payee_key":"a","bank_detail_sha256":"{h1}"}},{{"payee_key":"A","bank_detail_sha256":"{h1}"}}]}}"#
            ),
            &format!(
                r#"{{"schema_version":1,"suppliers":[{{"payee_key":"a","bank_detail_sha256":"{h1}","supplier_ref":"S1","supplier_id":"S2"}}]}}"#
            ),
        ] {
            let err = run_from_strs(&aba, bad_base, None).expect_err("bad base");
            assert!(!err.contains(&b1) && !err.contains(&a1), "{err}");
        }
        let valid_base = mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &b1, &a1)]);
        assert!(run_from_strs(&aba, &valid_base, Some("not json")).is_err());
    }

    #[test]
    fn rejects_malformed_callback_schemas() {
        let (aba, b1, a1, _, _) = sample_aba();
        let valid_base = mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &b1, &a1)]);
        for bad_cb in [
            r#"{"schema_version":2,"confirmations":[]}"#,
            r#"{"schema_version":1}"#,
            r#"{"schema_version":1,"confirmations":[1]}"#,
            r#"{"schema_version":1,"confirmations":[{}]}"#,
            r#"{"schema_version":1,"confirmations":[{"callback_id":"c1"}]}"#,
            r#"{"schema_version":1,"confirmations":[{"callback_id":"c1","revoked":false}]}"#,
            r#"{"schema_version":1,"confirmations":[{"callback_id":"c1","revoked":false,"payee_key":"a"}]}"#,
            r#"{"schema_version":1,"confirmations":[{"callback_id":"c1","revoked":false,"payee_key":"a","timestamp":"2026-12-09T10:00:00Z"}]}"#,
            r#"{"schema_version":1,"confirmations":[{"callback_id":"c1","revoked":false,"payee_key":"a","timestamp":"2026-12-09T10:00:00Z","expires_at":"2026-12-10T10:00:00Z","practitioner":123}]}"#,
            r#"{"schema_version":1,"confirmations":[{"callback_id":"dup","revoked":false,"payee_key":"a","timestamp":"2026-12-09T10:00:00Z","expires_at":"2026-12-10T10:00:00Z"},{"callback_id":"DUP","revoked":false,"payee_key":"b","timestamp":"2026-12-09T10:00:00Z","expires_at":"2026-12-10T10:00:00Z"}]}"#,
        ] {
            assert!(run_from_strs(&aba, &valid_base, Some(bad_cb)).is_err());
        }
    }

    #[test]
    fn writes_json_and_md_atomically_and_rejects_bad_timestamps_safely() {
        let (aba, b1, a1, _, _) = sample_aba();
        let valid_base = mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &b1, &a1)]);
        let dir = TempDir::new();
        let (p_aba, p_base, p_cb) = (
            dir.join("b.aba"),
            dir.join("base.json"),
            dir.join("cb.json"),
        );
        let (p_json, p_md) = (dir.join("out.json"), dir.join("out.md"));
        fs::write(&p_aba, &aba).unwrap();
        fs::write(&p_base, &valid_base).unwrap();
        fs::write(&p_cb, mk_callbacks(vec![])).unwrap();
        let out = run_file(&p_aba, &p_base, Some(&p_cb), Some(&p_json), Some(&p_md)).unwrap();
        assert!(out.json.at("status").is_str("PASS"));
        assert!(fs::read_to_string(&p_json).unwrap().contains("\"PASS\""));
        assert!(
            fs::read_to_string(&p_md)
                .unwrap()
                .contains("# ABA Payment Check")
        );
        assert!(run_file(&p_aba, &p_base, None, None, None).is_ok());
        assert!(run_file(&p_aba, &p_base, None, Some(&p_aba), None).is_err());
        assert!(run_file(&p_aba, &p_base, Some(&p_cb), Some(&p_cb), None).is_err());
    }

    #[test]
    fn rejects_multibyte_utf8_and_bad_timestamps_without_echo() {
        let (aba, b1, a1, _, _) = sample_aba();
        let valid_base = mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &b1, &a1)]);
        for bad_ts in [
            "2026-12-09",
            "2026-12-09T10:00:00X",
            "2026-12-09T10:00:00*10:00",
            "2026-12-09T10:00:00+10X00",
            "2026-12-09T10:00:00-25:00",
            "2026-12-09T10:00:00+10:60",
            "2026-12-09T24:00:00Z",
            "2026-12-09T10:60:00Z",
            "2026-12-09T10:00:60Z",
            "2026-12-09T1\u{00e9}:00:00Z",
            "\u{00e9}\u{00e9}\u{00e9}\u{00e9}\u{00e9}T\u{00e9}:\u{00e9}\u{00e9}:\u{00e9}\u{00e9}Z",
        ] {
            let err = parse_iso8601_utc(bad_ts, "timestamp", "unit").unwrap_err();
            assert!(!err.contains(bad_ts), "echoed raw timestamp: {err}");
        }
        let cb_utf8 = mk_callbacks(vec![cb_item(
            ("c-utf8", "p1", false),
            (
                "2026-12-09T1\u{00e9}:00:00+11:00",
                "2026-12-10T1\u{00e9}:00:00Z",
            ),
            (&"0".repeat(64), &"0".repeat(64), &"0".repeat(64)),
        )]);
        let err = run_from_strs(&aba, &valid_base, Some(&cb_utf8)).unwrap_err();
        assert!(!err.contains('\u{00e9}'));
    }

    #[test]
    fn scrubs_baseline_only_short_mixed_case_and_callback_fields() {
        let (aba, b1, a1, tb, ta) = sample_aba();
        let base_bsb = syn_bsb("064", "999");
        let base_json = mk_baseline_tuple(&[
            ("Lumbridge Civil Pty Ltd", &base_bsb, "Ab42"),
            ("Varrock Unseen Supplier", &base_bsb, "Zc8812"),
        ]);
        let t = compute_destination_tuple_sha256(
            "lumbridge civil pty ltd",
            &b1,
            &a1,
            "LUMBRIDGE CIVIL PTY LTD",
        );
        let (b, bh) = (
            crate::sha256(aba.as_bytes()),
            crate::sha256(base_json.as_bytes()),
        );
        let mut entry = cb_item(
            (
                &format!("cb-{base_bsb}-AB42"),
                &format!("prac-{base_bsb}-ab42"),
                false,
            ),
            ("2026-12-09T09:00:00-05:00", "2026-12-10T10:00:00+10:00"),
            (&t, &b, &bh),
        );
        entry.set("note", Json::str("checked ab42 and refZC8812ok"));
        let out = run_from_strs(&aba, &base_json, Some(&mk_callbacks(vec![entry]))).unwrap();
        let rec = &out.json.at("records").as_array().unwrap()[0];
        assert!(rec.at("callback_id").is_str("cb-***-***"));
        assert!(rec.at("callback_practitioner").is_str("prac-***-***"));
        assert!(rec.at("callback_note").is_str("checked *** and ref***ok"));
        let cbsb = base_bsb.replace('-', "");
        let leaks = [
            &b1, &a1, &tb, &ta, &base_bsb, &cbsb, "ab42", "Ab42", "AB42", "Zc8812", "ZC8812",
        ];
        assert_no_raw_leaks(&out, &leaks);
        assert_eq!(
            replace_ascii_ci("INV-ab420 ab42", "Ab42", true),
            "INV-ab420 ***"
        );
        assert_eq!(replace_ascii_ci("ab", "", false), "ab");
    }

    #[test]
    fn verifies_supplier_ref_and_holds_on_identity_mismatch() {
        let (aba, b1, a1, _, _) = sample_aba();
        let mk_ref_base = |sref: &str, prefix: &str| {
            pyjson::dumps(
                &Json::object([
                    ("schema_version", Json::int(1)),
                    (
                        "suppliers",
                        Json::Array(vec![Json::object([
                            ("account_title", Json::str("Lumbridge Civil Pty Ltd")),
                            ("bsb", Json::str(&b1)),
                            ("account_number", Json::str(&a1)),
                            ("supplier_ref", Json::str(sref)),
                            ("supplier_id", Json::str(sref)),
                            ("expected_lodgement_prefix", Json::str(prefix)),
                        ])]),
                    ),
                ]),
                true,
            )
        };
        let ok = run_from_strs(&aba, &mk_ref_base("INV-1042", "inv-"), None).unwrap();
        assert!(ok.json.at("status").is_str("PASS"));
        assert_eq!(
            ok.json
                .at("summary")
                .at("mutable_title_warning_count")
                .as_plain_int(),
            Some(&0.into())
        );
        assert!(!ok.markdown.contains("## Supplier Identity Warnings"));
        let bad_base = pyjson::dumps(
            &Json::object([
                ("schema_version", Json::int(1)),
                (
                    "suppliers",
                    Json::Array(vec![Json::object([
                        ("account_title", Json::str("Lumbridge Civil Pty Ltd")),
                        ("bsb", Json::str(&b1)),
                        ("account_number", Json::str(&a1)),
                        ("supplier_id", Json::str("INV-104")),
                    ])]),
                ),
            ]),
            true,
        );
        let hold = run_from_strs(&aba, &bad_base, None).unwrap();
        assert!(hold.json.at("status").is_str("BLOCKED"));
        let f0 = &hold.json.at("findings").as_array().unwrap()[0];
        assert!(f0.at("code").is_str(CODE_HOLD_BANK_DETAIL_CHANGE));
        assert!(f0.at("subcode").is_str(CODE_SUPPLIER_IDENTITY_MISMATCH));
    }
}
