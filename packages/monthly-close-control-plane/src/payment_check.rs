// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Deterministic Australian Direct Entry (ABA) batch validator, supplier
//! bank-detail change gate (`HOLD_BANK_DETAIL_CHANGE`), out-of-band callback
//! SHA-256 verification and duplicate payment detector.
//!
//! Security boundary: raw BSBs and full bank account numbers are NEVER emitted
//! in JSON reports, Markdown workpapers, stdout, stderr or error messages.
//! Digests of bank details, the ABA file and the callback file are HMAC-SHA256 under the baseline's
//! `digest_key`, so they cannot be reversed by trying each account number.
//! Digests prove evidence integrity only, not payment authorisation or
//! bank-account ownership; this command never auto-releases or posts payments.

use crate::{
    Result,
    audit_log::hmac_sha256,
    clearing_tieout::{format_cents, read_input_no_follow, resolve_output_paths, write_atomic},
    isodate,
    pyjson::{self, Json},
    redact,
};
use num_traits::ToPrimitive;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fmt::Write as _,
    path::Path,
};

pub const SCHEMA_VERSION: i64 = 1;
pub const CODE_HOLD_BANK_DETAIL_CHANGE: &str = "HOLD_BANK_DETAIL_CHANGE";
pub const CODE_CALLBACK_VERIFIED: &str = "CALLBACK_VERIFIED";
pub const CODE_SUPPLIER_IDENTITY_MISMATCH: &str = "SUPPLIER_IDENTITY_MISMATCH";
pub const CODE_DUPLICATE_PAYMENT: &str = "DUPLICATE_PAYMENT";
pub const CODE_DUPLICATE_SUPPLIER_AMOUNT: &str = "DUPLICATE_SUPPLIER_AMOUNT";
pub const REVIEW_NOTICE: &str = "This payment check is a review aid only. It never auto-releases, approves or posts payments. Offline JSON callback files record structured practitioner attestation only (not cryptographic authentication, and callback_id uniqueness is file-local rather than cross-run replay protection); CALLBACK_VERIFIED exits 2 (REVIEW, never 0 PASS) and requires independent practitioner review, sign-off and bank-portal authorisation before any payment release.";
pub const CALLBACK_ATTESTATION_NOTICE: &str = "Offline JSON callback files record structured practitioner attestation only (not cryptographic authentication); callback_id uniqueness is file-local (not cross-run replay protection); CALLBACK_VERIFIED exits 2 (REVIEW, never 0 PASS) and requires independent practitioner verification, sign-off and bank-portal authorisation before payment release.";
pub const MUTABLE_TITLE_WARNING: &str = "ABA account_title is mutable and not proof of supplier identity; verify against the underlying supplier invoice before payment release unless an independent baseline supplier reference matched.";
pub const DIGEST_SCOPE_NOTICE: &str = "Digests prove evidence integrity only, not payment authorisation or bank-account ownership; never auto-release or auto-post payments.";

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

/// HMAC-SHA256 of the ABA or callback file under the baseline's `digest_key`.
///
/// Either file can hold bank details amongst text that is easy to guess, so a plain digest
/// could be reversed by trying account numbers.
pub fn compute_file_sha256(digest_key: &str, raw: &str) -> String {
    hmac_sha256(digest_key.as_bytes(), raw.as_bytes())
}

/// HMAC-SHA256 of a BSB and account number under the baseline's `digest_key`.
pub fn compute_bank_detail_sha256(digest_key: &str, bsb: &str, account_number: &str) -> String {
    let payload = Json::object([
        ("schema", Json::str("arp.bank_detail.v1")),
        ("bsb", Json::str(bsb)),
        ("account_number", Json::str(account_number)),
    ]);
    hmac_sha256(
        digest_key.as_bytes(),
        pyjson::dumps(&payload, true).as_bytes(),
    )
}

/// HMAC-SHA256 of a payee and its bank details under the baseline's `digest_key`.
pub fn compute_destination_tuple_sha256(
    digest_key: &str,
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
    hmac_sha256(
        digest_key.as_bytes(),
        pyjson::dumps(&payload, true).as_bytes(),
    )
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
    let norm = raw_acct.trim().to_ascii_lowercase();
    let compact: String = norm
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && *c != '-')
        .collect();
    set.insert(compact);
    set.insert(norm);
}

type TokenBucket = HashMap<Box<[u8]>, usize>;

struct SecretIndex {
    tokens: Vec<String>,
    buckets: Vec<(usize, TokenBucket)>,
    min_len: usize,
    has_star: bool,
}

impl SecretIndex {
    fn new(raw_tokens: Vec<String>) -> Self {
        let mut tokens = Vec::with_capacity(raw_tokens.len());
        let mut by_len: BTreeMap<usize, TokenBucket> = BTreeMap::new();
        let mut has_star = false;
        for tok in raw_tokens {
            let lower = tok.to_ascii_lowercase();
            let idx = tokens.len();
            if !lower.is_empty() && lower.is_ascii() {
                has_star |= lower.contains('*');
                by_len
                    .entry(lower.len())
                    .or_default()
                    .entry(Box::from(lower.as_bytes()))
                    .or_insert(idx);
            }
            tokens.push(lower);
        }
        let buckets: Vec<_> = by_len.into_iter().rev().collect();
        let min_len = buckets.last().map_or(usize::MAX, |(len, _)| *len);
        Self {
            tokens,
            buckets,
            min_len,
            has_star,
        }
    }

    fn matching_indices(&self, raw: &str) -> Vec<usize> {
        if raw.len() < self.min_len {
            return Vec::new();
        }
        let lower = raw.to_ascii_lowercase();
        let bytes = lower.as_bytes();
        let active_buckets = self
            .buckets
            .iter()
            .filter(|(len, _)| *len <= bytes.len())
            .count();
        let mut hits = Vec::new();
        if active_buckets * 2 < self.tokens.len() || bytes.len() <= 1024 {
            for (len, map) in &self.buckets {
                if *len > bytes.len() {
                    continue;
                }
                for window in bytes.windows(*len) {
                    if let Some(&idx) = map.get(window) {
                        hits.push(idx);
                    }
                }
            }
            hits.sort_unstable();
            hits.dedup();
        } else {
            for (idx, tok) in self.tokens.iter().enumerate() {
                if !tok.is_empty() && tok.is_ascii() && lower.contains(tok.as_str()) {
                    hits.push(idx);
                }
            }
        }
        hits
    }
}

fn collect_sensitive_tokens(
    aba: &AbaFile,
    baseline: &BTreeMap<String, BaselineEntry>,
) -> SecretIndex {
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
    SecretIndex::new(tokens)
}

fn has_whitespace_boundary(text: &str, start: usize, end: usize) -> bool {
    let prev_ok = text[..start]
        .chars()
        .next_back()
        .is_none_or(char::is_whitespace);
    let next_ok = text[end..].chars().next().is_none_or(char::is_whitespace);
    prev_ok && next_ok
}

fn replace_ascii_ci(text: &str, needle: &str) -> String {
    let lower_needle = needle.to_ascii_lowercase();
    if lower_needle.is_empty() || !lower_needle.is_ascii() || text.len() < lower_needle.len() {
        return text.to_string();
    }
    let lower_text = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    while let Some(rel) = lower_text[cursor..].find(&lower_needle) {
        let start = cursor + rel;
        out.push_str(&text[cursor..start]);
        out.push_str("***");
        cursor = start + lower_needle.len();
    }
    out.push_str(&text[cursor..]);
    out
}

fn scrub_text(raw: &str, secrets: &SecretIndex) -> String {
    if secrets.has_star {
        let mut cleaned = raw.to_string();
        for secret in &secrets.tokens {
            cleaned = replace_ascii_ci(&cleaned, secret);
        }
        return redact::credentials(&cleaned);
    }
    let hits = secrets.matching_indices(raw);
    if hits.is_empty() {
        return redact::credentials(raw);
    }
    let mut cleaned = raw.to_string();
    for idx in hits {
        cleaned = replace_ascii_ci(&cleaned, &secrets.tokens[idx]);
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

fn parse_detail(
    digest_key: &str,
    line: &str,
    line_no: usize,
    record_index: usize,
) -> Result<AbaDetail> {
    let p = parse_detail_parts(line, line_no)?;
    let payee_key = normalise_payee_key(&p.account_title);
    let bank_detail_sha256 = compute_bank_detail_sha256(digest_key, &p.bsb, &p.account_number);
    let destination_tuple_sha256 = compute_destination_tuple_sha256(
        digest_key,
        &payee_key,
        &p.bsb,
        &p.account_number,
        &p.account_title,
    );
    let trace_bank_detail_sha256 =
        compute_bank_detail_sha256(digest_key, &p.trace_bsb, &p.trace_account);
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

fn parse_aba(digest_key: &str, raw: &str) -> Result<AbaFile> {
    let lines = split_aba_lines(raw)?;
    let header = parse_header(lines[0])?;
    let last_idx = lines.len() - 1;
    let mut details = Vec::with_capacity(last_idx - 1);
    for (idx, line) in lines[1..last_idx].iter().enumerate() {
        details.push(parse_detail(digest_key, line, idx + 2, idx + 1)?);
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

fn resolve_baseline_tuple(
    digest_key: &str,
    entry: &Json,
    label: &str,
) -> Result<(Option<String>, Vec<String>)> {
    let raw_bsb = opt_nonempty_str(entry, "bsb", label)?;
    let raw_acct = opt_nonempty_str(entry, "account_number", label)?;
    match (raw_bsb, raw_acct) {
        (Some(b), Some(a)) => {
            let bsb = normalise_baseline_bsb(&b).map_err(|e| format!("{label}: {e}"))?;
            let acct = validate_account_str(&a, label)?;
            let hash = compute_bank_detail_sha256(digest_key, &bsb, &acct);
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

fn resolve_baseline_entry(digest_key: &str, entry: &Json, idx: usize) -> Result<BaselineEntry> {
    let label = format!("baseline supplier {idx}");
    let raw_hash = opt_nonempty_str(entry, "bank_detail_sha256", &label)?;
    if let Some(h) = raw_hash.as_deref()
        && !is_sha256_hex(h)
    {
        return Err(format!(
            "{label}: bank_detail_sha256 must be 64 lowercase hex characters"
        ));
    }
    let (tuple_hash, raw_tokens) = resolve_baseline_tuple(digest_key, entry, &label)?;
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

struct Baseline {
    digest_key: String,
    suppliers: BTreeMap<String, BaselineEntry>,
}

fn parse_baseline(raw: &str) -> Result<Baseline> {
    let doc = pyjson::loads(raw).map_err(|_| "invalid payment-check baseline JSON")?;
    check_schema_v1(&doc, "baseline")?;
    let digest_key = opt_nonempty_str(&doc, "digest_key", "baseline")?
        .filter(|key| is_sha256_hex(key))
        .ok_or(
            "baseline needs a 'digest_key' of 64 lowercase hex characters from a random \
             source, such as `openssl rand -hex 32`",
        )?;
    let suppliers = doc
        .get("suppliers")
        .and_then(Json::as_array)
        .ok_or("baseline JSON missing 'suppliers' array")?;
    let mut map = BTreeMap::new();
    let mut seen_refs = BTreeSet::new();
    for (idx, entry) in suppliers.iter().enumerate() {
        if entry.as_object().is_none() {
            return Err(format!("baseline supplier {idx} must be a JSON object"));
        }
        let key = resolve_baseline_key(entry, idx)?;
        let item = resolve_baseline_entry(&digest_key, entry, idx)?;
        if let Some(sref) = &item.supplier_ref
            && !seen_refs.insert(sref.clone())
        {
            return Err(format!("baseline repeats supplier_ref at index {idx}"));
        }
        if map.insert(key, item).is_some() {
            return Err(format!("baseline repeats payee_key at index {idx}"));
        }
    }
    Ok(Baseline {
        digest_key,
        suppliers: map,
    })
}

fn is_safe_token(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 128
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'@' | b'-'))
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
    if !is_safe_token(&callback_id) {
        return Err(format!(
            "{label}: invalid 'callback_id' token (expected 1..=128 ASCII [A-Za-z0-9._@-])"
        ));
    }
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
    if !practitioner.is_empty() && !is_safe_token(&practitioner) {
        return Err(format!(
            "{label}: invalid 'practitioner' token (expected 1..=128 ASCII [A-Za-z0-9._@-])"
        ));
    }
    let metadata_valid = !practitioner.is_empty();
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
    ctx: &EvalCtx<'_>,
) -> std::result::Result<(), (&'static str, u8)> {
    if !cb.metadata_valid {
        Err(("invalid_metadata", 1))
    } else if cb.destination_tuple_sha256 != detail.destination_tuple_sha256 {
        Err(("hash_mismatch", 2))
    } else if cb.batch_sha256 != ctx.aba_sha256 {
        Err(("stale_batch_hash", 3))
    } else if cb.baseline_sha256 != ctx.baseline_sha256 {
        Err(("stale_baseline_hash", 4))
    } else if cb.expires_at_date_ord < ctx.batch_date_ord
        || cb.timestamp_utc_secs > cb.expires_at_utc_secs
        || ctx.as_of_utc_secs > cb.expires_at_utc_secs
    {
        Err(("expired_callback", 6))
    } else if cb.timestamp_utc_secs > ctx.as_of_utc_secs {
        Err(("future_callback", 5))
    } else {
        Ok(())
    }
}

fn match_callback<'a>(
    detail: &AbaDetail,
    ctx: &EvalCtx<'a>,
) -> (&'static str, Option<&'a CallbackEntry>) {
    let by_payee = ctx
        .callback_index
        .by_payee
        .get(detail.payee_key.as_str())
        .map_or(&[][..], Vec::as_slice);
    let by_tuple = ctx
        .callback_index
        .by_tuple
        .get(detail.destination_tuple_sha256.as_str())
        .map_or(&[][..], Vec::as_slice);
    if by_payee
        .iter()
        .chain(by_tuple)
        .any(|&idx| ctx.callbacks[idx].revoked)
    {
        return ("revoked", None);
    }
    if by_tuple.len() > 1 {
        return ("conflicting_callbacks", None);
    }
    let mut best: Option<(&'static str, u8)> = None;
    let mut verified: Option<&'a CallbackEntry> = None;
    for &idx in by_payee {
        let cb = &ctx.callbacks[idx];
        match classify_callback(cb, detail, ctx) {
            Ok(()) => verified = Some(cb),
            Err((label, rank)) if best.is_none_or(|(_, r)| rank > r) => {
                best = Some((label, rank));
            }
            Err(_) => {}
        }
    }
    if let Some(cb) = verified {
        if by_payee.len() > 1 {
            return ("conflicting_callbacks", None);
        }
        return ("verified", Some(cb));
    }
    (best.map_or("none", |(label, _)| label), None)
}

fn lodgement_matches_ref(norm_lodg: &str, expected_ref: &str) -> bool {
    let mut pos = 0usize;
    while let Some(rel) = norm_lodg[pos..].find(expected_ref) {
        let start = pos + rel;
        let end = start + expected_ref.len();
        if has_whitespace_boundary(norm_lodg, start, end) {
            return true;
        }
        let step = norm_lodg[start..].chars().next().map_or(1, char::len_utf8);
        pos = start + step;
    }
    false
}

fn count_matching_supplier_refs(
    norm_lodg: &str,
    baseline: &BTreeMap<String, BaselineEntry>,
) -> usize {
    baseline
        .values()
        .filter(|e| {
            e.supplier_ref
                .as_deref()
                .is_some_and(|r| lodgement_matches_ref(norm_lodg, r))
        })
        .count()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum IdentityCheck {
    IndependentRefVerified,
    MutableTitleOnly,
    IdentityMismatch,
}

fn check_baseline_identity(entry: &BaselineEntry, lodgement_ref: &str) -> IdentityCheck {
    let norm = normalise_lodgement_ref(lodgement_ref);
    let prefix_ok = entry
        .expected_lodgement_prefix
        .as_deref()
        .is_none_or(|p| norm.starts_with(p));
    if !prefix_ok {
        return IdentityCheck::IdentityMismatch;
    }
    match entry.supplier_ref.as_deref() {
        Some(sref) if lodgement_matches_ref(&norm, sref) => IdentityCheck::IndependentRefVerified,
        Some(_) => IdentityCheck::IdentityMismatch,
        None => IdentityCheck::MutableTitleOnly,
    }
}

struct CallbackIndex<'a> {
    by_payee: HashMap<&'a str, Vec<usize>>,
    by_tuple: HashMap<&'a str, Vec<usize>>,
}

impl<'a> CallbackIndex<'a> {
    fn new(callbacks: &'a [CallbackEntry]) -> Self {
        let mut by_payee: HashMap<&'a str, Vec<usize>> = HashMap::new();
        let mut by_tuple: HashMap<&'a str, Vec<usize>> = HashMap::new();
        for (idx, cb) in callbacks.iter().enumerate() {
            by_payee.entry(cb.payee_key.as_str()).or_default().push(idx);
            by_tuple
                .entry(cb.destination_tuple_sha256.as_str())
                .or_default()
                .push(idx);
        }
        Self { by_payee, by_tuple }
    }
}

struct EvalCtx<'a> {
    baseline: &'a BTreeMap<String, BaselineEntry>,
    callbacks: &'a [CallbackEntry],
    callback_index: &'a CallbackIndex<'a>,
    aba_sha256: &'a str,
    baseline_sha256: &'a str,
    batch_date_ord: i32,
    as_of_utc_secs: i64,
    secrets: &'a SecretIndex,
}

fn hold_reason(baseline_status: &str, cb_status: &str) -> String {
    if baseline_status == "absent_from_baseline" {
        format!("Payee is absent from verified baseline (callback: {cb_status}); fail-closed hold.")
    } else if baseline_status == "matched" {
        format!(
            "Authoritative callback gate ({cb_status}) blocks baseline-matching payment; hold active."
        )
    } else {
        format!(
            "Payee BSB or account differs from verified baseline, or the baseline digest was not made with this digest_key (callback: {cb_status}); hold active."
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
        let ts = scrub_text(&cb.timestamp, ctx.secrets);
        let exp = scrub_text(&cb.expires_at, ctx.secrets);
        // A note can hold an account number in any form, or one that is not in either file.
        let note = cb
            .note
            .as_deref()
            .map(|n| scrub_text(n, ctx.secrets).replace(char::is_numeric, "*"));
        return RecordEvaluation {
            detail,
            gate_status: GateStatus::CallbackVerified,
            baseline_status,
            identity_status,
            identity_warning,
            callback_status: cb_status,
            reason: format!(
                "Bank-detail change ({baseline_status}) confirmed by callback attestation (callback_id '{cb_id}', practitioner '{prac}', {ts}, expires {exp}). {CALLBACK_ATTESTATION_NOTICE}"
            ),
            callback_id: Some(cb_id),
            practitioner: Some(prac),
            timestamp: Some(ts),
            expires_at: Some(exp),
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

fn callback_blocks_baseline(detail: &AbaDetail, ctx: &EvalCtx<'_>) -> Option<&'static str> {
    let (cb_status, _) = match_callback(detail, ctx);
    matches!(cb_status, "revoked" | "conflicting_callbacks").then_some(cb_status)
}

fn evaluate_matched_bank(
    detail: AbaDetail,
    identity_status: &'static str,
    identity_warning: Option<&'static str>,
    ctx: &EvalCtx<'_>,
) -> RecordEvaluation {
    if let Some(cb_status) = callback_blocks_baseline(&detail, ctx) {
        return plain_eval(
            detail,
            GateStatus::HoldBankDetailChange,
            "matched",
            identity_status,
            identity_warning,
            cb_status,
            hold_reason("matched", cb_status),
        );
    }
    plain_eval(
        detail,
        GateStatus::VerifiedBaseline,
        "matched",
        identity_status,
        identity_warning,
        "none",
        "Destination BSB and account matched verified supplier baseline.".into(),
    )
}

fn identity_mismatch_eval(detail: AbaDetail) -> RecordEvaluation {
    plain_eval(
        detail,
        GateStatus::HoldBankDetailChange,
        "supplier_identity_mismatch",
        "supplier_identity_mismatch",
        None,
        "none",
        format!(
            "{CODE_SUPPLIER_IDENTITY_MISMATCH}: ABA lodgement reference does not match baseline supplier reference; hold active."
        ),
    )
}

fn evaluate_record(detail: AbaDetail, ctx: &EvalCtx<'_>) -> RecordEvaluation {
    let norm_lodg = normalise_lodgement_ref(&detail.lodgement_ref);
    if count_matching_supplier_refs(&norm_lodg, ctx.baseline) > 1 {
        return identity_mismatch_eval(detail);
    }
    let Some(entry) = ctx.baseline.get(&detail.payee_key) else {
        return evaluate_hold_or_callback(
            detail,
            "absent_from_baseline",
            "unverified_payee",
            None,
            ctx,
        );
    };
    let (identity_status, identity_warning) =
        match check_baseline_identity(entry, &detail.lodgement_ref) {
            IdentityCheck::IndependentRefVerified => ("verified_supplier_ref", None),
            IdentityCheck::MutableTitleOnly => {
                ("mutable_account_title_only", Some(MUTABLE_TITLE_WARNING))
            }
            IdentityCheck::IdentityMismatch => return identity_mismatch_eval(detail),
        };
    if entry.bank_detail_sha256 == detail.bank_detail_sha256 {
        return evaluate_matched_bank(detail, identity_status, identity_warning, ctx);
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
    secrets: &SecretIndex,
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
    secrets: &SecretIndex,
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

fn detect_duplicates(details: &[AbaDetail], secrets: &SecretIndex) -> Vec<DuplicateFlag> {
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

fn record_to_json(ev: &RecordEvaluation, secrets: &SecretIndex) -> Json {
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

fn attach_callback_finding_fields(obj: &mut Json, ev: &RecordEvaluation) {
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
}

fn push_gate_finding(ev: &RecordEvaluation, secrets: &SecretIndex, out: &mut Vec<Json>) {
    if ev.gate_status == GateStatus::VerifiedBaseline && ev.identity_warning.is_none() {
        return;
    }
    let d = &ev.detail;
    let (code, severity, reason) = match ev.gate_status {
        GateStatus::HoldBankDetailChange => {
            (CODE_HOLD_BANK_DETAIL_CHANGE, "HOLD", ev.reason.as_str())
        }
        GateStatus::CallbackVerified => (CODE_CALLBACK_VERIFIED, "REVIEW", ev.reason.as_str()),
        GateStatus::VerifiedBaseline => (
            "MUTABLE_ACCOUNT_TITLE_WARNING",
            "REVIEW",
            MUTABLE_TITLE_WARNING,
        ),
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
        ("reason", Json::str(reason)),
    ]);
    attach_callback_finding_fields(&mut obj, ev);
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
    secrets: &SecretIndex,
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

fn header_to_json(h: &AbaHeader, secrets: &SecretIndex) -> Json {
    Json::object([
        (
            "reel_sequence",
            Json::str(&scrub_text(&h.reel_sequence, secrets)),
        ),
        (
            "financial_institution",
            Json::str(&scrub_text(&h.financial_institution, secrets)),
        ),
        ("user_name", Json::str(&scrub_text(&h.user_name, secrets))),
        ("user_id", Json::str(&scrub_text(&h.user_id, secrets))),
        (
            "description",
            Json::str(&scrub_text(&h.description, secrets)),
        ),
        (
            "processing_date_ddmmyy",
            Json::str(&scrub_text(&h.processing_date_ddmmyy, secrets)),
        ),
        (
            "processing_date_iso",
            Json::str(&scrub_text(&h.processing_date_iso, secrets)),
        ),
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
    (
        summary,
        holds > 0,
        verified > 0 || !dups.is_empty() || mutable_warnings > 0,
    )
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

fn is_bidi_format_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

fn md_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_control() || is_bidi_format_char(ch) {
            out.push(' ');
        } else if matches!(
            ch,
            '\\' | '`'
                | '*'
                | '_'
                | '['
                | ']'
                | '('
                | ')'
                | '<'
                | '>'
                | '|'
                | '~'
                | ':'
                | '&'
                | '.'
                | '@'
        ) {
            out.push('\\');
            out.push(ch);
        } else {
            out.push(ch);
        }
    }
    out
}

struct ReportMeta<'a> {
    status: &'a str,
    hold_active: bool,
    aba_sha256: &'a str,
    baseline_sha256: &'a str,
    callbacks_sha256: Option<&'a str>,
    as_of_utc: &'a str,
    result_sha256: &'a str,
}

fn render_markdown(
    meta: &ReportMeta<'_>,
    aba: &AbaFile,
    evals: &[RecordEvaluation],
    dups: &[DuplicateFlag],
    secrets: &SecretIndex,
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
    let fi = md_escape(&scrub_text(&aba.header.financial_institution, secrets));
    let reel = md_escape(&scrub_text(&aba.header.reel_sequence, secrets));
    let uid = md_escape(&scrub_text(&aba.header.user_id, secrets));
    let pdate = md_escape(&scrub_text(&aba.header.processing_date_iso, secrets));
    let as_of = md_escape(&scrub_text(meta.as_of_utc, secrets));
    let _ = writeln!(
        md,
        "- Institution: {fi} | Reel: `{reel}` | User ID: {uid} | Processing date: `{pdate}` | Verification as-of: `{as_of}`"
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
        "- ABA HMAC-SHA256: `{}`\n- Baseline SHA-256: `{}`\n- Callbacks HMAC-SHA256: `{}`\n- Result SHA-256: `{}`",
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

fn render_md_table(md: &mut String, evals: &[RecordEvaluation], secrets: &SecretIndex) {
    let _ = writeln!(md, "## Payment Detail Verification\n");
    let _ = writeln!(
        md,
        "| Line | Payee | Lodgement Ref | Masked Bank | Amount | Code | Baseline | Gate Status | Bank Detail HMAC-SHA256 |"
    );
    let _ = writeln!(
        md,
        "| --- | --- | --- | --- | ---: | --- | --- | --- | --- |"
    );
    for ev in evals {
        let d = &ev.detail;
        let _ = writeln!(
            md,
            "| {} | {} | {} | `{} {}` | {} | `{}` | `{}` | `{}` | `{}` |",
            d.line_number,
            md_escape(&scrub_text(&d.payee_key, secrets)),
            md_escape(&scrub_text(&d.lodgement_ref, secrets)),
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

fn format_md_eval_reason(ev: &RecordEvaluation) -> String {
    if ev.gate_status != GateStatus::CallbackVerified {
        return ev.reason.clone();
    }
    let cb_id = md_escape(ev.callback_id.as_deref().unwrap_or(""));
    let prac = md_escape(ev.practitioner.as_deref().unwrap_or(""));
    let ts = ev.timestamp.as_deref().unwrap_or("");
    let exp = ev.expires_at.as_deref().unwrap_or("");
    let note = ev
        .callback_note
        .as_deref()
        .map(|n| format!(" Note: {}.", md_escape(n)))
        .unwrap_or_default();
    format!(
        "Bank-detail change ({}) confirmed by callback attestation (callback_id '{cb_id}', practitioner '{prac}', {ts}, expires {exp}).{note} {CALLBACK_ATTESTATION_NOTICE}",
        ev.baseline_status
    )
}

fn render_md_findings(
    md: &mut String,
    evals: &[RecordEvaluation],
    dups: &[DuplicateFlag],
    secrets: &SecretIndex,
) {
    let _ = writeln!(md, "## Findings and Review Flags\n");
    let mut any = false;
    for ev in evals {
        if ev.gate_status != GateStatus::VerifiedBaseline || ev.identity_warning.is_some() {
            any = true;
            let code = if ev.gate_status == GateStatus::VerifiedBaseline {
                "MUTABLE_ACCOUNT_TITLE_WARNING"
            } else {
                ev.gate_status.as_str()
            };
            let msg = if ev.gate_status == GateStatus::VerifiedBaseline {
                MUTABLE_TITLE_WARNING.to_string()
            } else {
                format_md_eval_reason(ev)
            };
            let _ = writeln!(
                md,
                "- `{code}` (line {}, {}): {msg}",
                ev.detail.line_number,
                md_escape(&scrub_text(&ev.detail.payee_key, secrets)),
            );
        }
    }
    for dup in dups {
        any = true;
        let _ = writeln!(
            md,
            "- `{}` (lines {:?}, {}): {}",
            dup.code,
            dup.line_numbers,
            md_escape(&dup.payee_key),
            dup.reason
        );
    }
    if !any {
        let _ = writeln!(
            md,
            "None. All payment detail records matched verified baseline accounts with independent supplier references, intact Type 7 control totals and zero duplicate payment flags."
        );
    }
}

struct OutputParts<'a> {
    status: &'a str,
    hold_active: bool,
    aba_sha256: &'a str,
    baseline_sha256: &'a str,
    callbacks_sha256: Option<&'a str>,
    as_of_utc: &'a str,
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
        ("verification_as_of_utc", Json::str(parts.as_of_utc)),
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
        ("review_notice", Json::str(REVIEW_NOTICE)),
        ("digest_scope_notice", Json::str(DIGEST_SCOPE_NOTICE)),
        ("verification_as_of_utc", Json::str(parts.as_of_utc)),
        ("aba_sha256", Json::str(parts.aba_sha256)),
        ("baseline_sha256", Json::str(parts.baseline_sha256)),
        ("callbacks_sha256", cb_json),
        ("header", parts.header_json.clone()),
        ("summary", parts.summary_json.clone()),
        ("totals", parts.totals_json.clone()),
        ("warnings", parts.warnings_json.clone()),
        ("records", parts.records_json.clone()),
        ("findings", parts.findings_json.clone()),
    ]);
    crate::sha256(pyjson::dumps(&core, true).as_bytes())
}

struct DigestInputs<'a> {
    aba_sha256: &'a str,
    baseline_sha256: &'a str,
    callbacks_sha256: Option<&'a str>,
    as_of_utc: &'a str,
}

fn assemble_output(
    digests: &DigestInputs<'_>,
    aba: &AbaFile,
    evals: &[RecordEvaluation],
    dups: &[DuplicateFlag],
    secrets: &SecretIndex,
) -> PaymentCheckOutput {
    let (summary_json, hold_active, has_review) = build_summary(evals, dups);
    let status = if hold_active {
        "BLOCKED"
    } else if has_review {
        "REVIEW"
    } else {
        "PASS"
    };
    let as_of_scrubbed = scrub_text(digests.as_of_utc, secrets);
    let parts = OutputParts {
        status,
        hold_active,
        aba_sha256: digests.aba_sha256,
        baseline_sha256: digests.baseline_sha256,
        callbacks_sha256: digests.callbacks_sha256,
        as_of_utc: &as_of_scrubbed,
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
        aba_sha256: digests.aba_sha256,
        baseline_sha256: digests.baseline_sha256,
        callbacks_sha256: digests.callbacks_sha256,
        as_of_utc: &as_of_scrubbed,
        result_sha256: &result_sha256,
    };
    let markdown = render_markdown(&meta, aba, evals, dups, secrets);
    PaymentCheckOutput {
        json: build_output_json(parts, &result_sha256),
        markdown,
    }
}

fn system_time_to_utc(now: std::time::SystemTime) -> Result<(i64, String)> {
    let dur = now
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "system clock is before UNIX epoch")?;
    let secs = dur.as_secs();
    let epoch_ord = isodate::ordinal(isodate::Date::new(1970, 1, 1).unwrap());
    let day_off = i32::try_from(secs / 86_400)
        .ok()
        .and_then(|d| epoch_ord.checked_add(d))
        .filter(|&ord| ord <= 3_652_059);
    let Some((date, ord)) = day_off.and_then(|o| isodate::from_ordinal(o).map(|d| (d, o))) else {
        return Err("system clock out of supported ISO date range".into());
    };
    let rem = (secs % 86_400) as i64;
    let iso = format!(
        "{}T{:02}:{:02}:{:02}Z",
        date.iso(),
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    );
    Ok((i64::from(ord) * 86_400 + rem, iso))
}

fn resolve_as_of_utc(as_of: Option<&str>) -> Result<(i64, String)> {
    match as_of {
        Some(raw) => {
            let (_, secs) = parse_iso8601_utc(raw, "as_of", "--as-of")?;
            Ok((secs, raw.trim().to_string()))
        }
        None => system_time_to_utc(std::time::SystemTime::now()),
    }
}

pub fn run_from_strs(
    aba_raw: &str,
    baseline_raw: &str,
    callbacks_raw: Option<&str>,
    as_of: Option<&str>,
) -> Result<PaymentCheckOutput> {
    redact::begin();
    let Baseline {
        digest_key,
        suppliers: baseline,
    } = parse_baseline(baseline_raw)?;
    let aba = parse_aba(&digest_key, aba_raw)?;
    let callbacks = callbacks_raw
        .map(parse_callbacks)
        .transpose()?
        .unwrap_or_default();
    let (as_of_utc_secs, as_of_utc) = resolve_as_of_utc(as_of)?;
    let aba_sha256 = compute_file_sha256(&digest_key, aba_raw);
    let baseline_sha256 = crate::sha256(baseline_raw.as_bytes());
    let callbacks_sha256 = callbacks_raw.map(|raw| compute_file_sha256(&digest_key, raw));
    let secrets = collect_sensitive_tokens(&aba, &baseline);
    let callback_index = CallbackIndex::new(&callbacks);
    let ctx = EvalCtx {
        baseline: &baseline,
        callbacks: &callbacks,
        callback_index: &callback_index,
        aba_sha256: &aba_sha256,
        baseline_sha256: &baseline_sha256,
        batch_date_ord: isodate::ordinal(aba.header.processing_date),
        as_of_utc_secs,
        secrets: &secrets,
    };
    let evals: Vec<RecordEvaluation> = aba
        .details
        .iter()
        .cloned()
        .map(|d| evaluate_record(d, &ctx))
        .collect();
    let dups = detect_duplicates(&aba.details, &secrets);
    let digests = DigestInputs {
        aba_sha256: &aba_sha256,
        baseline_sha256: &baseline_sha256,
        callbacks_sha256: callbacks_sha256.as_deref(),
        as_of_utc: &as_of_utc,
    };
    Ok(assemble_output(&digests, &aba, &evals, &dups, &secrets))
}

pub struct RunConfig<'a> {
    pub aba_path: &'a Path,
    pub baseline_path: &'a Path,
    pub callbacks_path: Option<&'a Path>,
    pub out_json: Option<&'a Path>,
    pub out_md: Option<&'a Path>,
    pub as_of: Option<&'a str>,
    pub verify_artifact: Option<&'a Path>,
}

fn parse_control_status(raw: &str) -> Result<&'static str> {
    match raw {
        "PASS" => Ok("PASS"),
        "REVIEW" => Ok("REVIEW"),
        "BLOCKED" => Ok("BLOCKED"),
        _ => Err("artifact status must be PASS, REVIEW or BLOCKED".into()),
    }
}

fn recompute_artifact_digests(doc: &Json) -> Result<(&'static str, String, String)> {
    let req_str = |k: &str| {
        doc.get(k)
            .and_then(Json::as_pystr)
            .and_then(pyjson::PyStr::to_utf8)
            .ok_or_else(|| format!("artifact missing string '{k}'"))
    };
    let req_key = |k: &str| {
        doc.get(k)
            .cloned()
            .ok_or_else(|| format!("artifact missing '{k}'"))
    };
    let status = parse_control_status(&req_str("status")?)?;
    let hold = doc
        .get("hold_active")
        .and_then(Json::as_bool)
        .ok_or("artifact missing boolean 'hold_active'")?;
    let as_of = req_str("verification_as_of_utc")?;
    let body = [
        ("status", Json::str(status)),
        ("hold_active", Json::Bool(hold)),
        ("review_notice", Json::str(&req_str("review_notice")?)),
        (
            "digest_scope_notice",
            Json::str(&req_str("digest_scope_notice")?),
        ),
        ("aba_sha256", Json::str(&req_str("aba_sha256")?)),
        ("baseline_sha256", Json::str(&req_str("baseline_sha256")?)),
        ("callbacks_sha256", req_key("callbacks_sha256")?),
        ("header", req_key("header")?),
        ("summary", req_key("summary")?),
        ("totals", req_key("totals")?),
        ("warnings", req_key("warnings")?),
        ("records", req_key("records")?),
        ("findings", req_key("findings")?),
    ];
    let body_sha = crate::sha256(pyjson::dumps(&Json::object(body.clone()), true).as_bytes());
    // `schema_version`, `result_sha256` and the 14 fields that it covers.
    if doc.keys().is_some_and(|keys| keys.len() > 16) {
        return Err("artifact has a field that payment-check does not write".into());
    }
    let mut full = Vec::with_capacity(14);
    full.extend_from_slice(&body[..4]);
    full.push(("verification_as_of_utc", Json::str(&as_of)));
    full.extend_from_slice(&body[4..]);
    let full_obj = Json::Object(
        full.into_iter()
            .map(|(k, v)| (pyjson::PyStr::from(k), v))
            .collect(),
    );
    let res_sha = crate::sha256(pyjson::dumps(&full_obj, true).as_bytes());
    Ok((status, res_sha, body_sha))
}

fn check_callbacks_fresh(
    doc: &Json,
    batch_ord: i32,
    cb_raw: &str,
    as_of_utc_secs: i64,
) -> Result<bool> {
    let callbacks = parse_callbacks(cb_raw)?;
    let valid_tuples: HashSet<&str> = callbacks
        .iter()
        .filter(|cb| {
            !cb.revoked
                && cb.expires_at_date_ord >= batch_ord
                && cb.timestamp_utc_secs <= cb.expires_at_utc_secs
                && cb.timestamp_utc_secs <= as_of_utc_secs
                && as_of_utc_secs <= cb.expires_at_utc_secs
        })
        .map(|cb| cb.destination_tuple_sha256.as_str())
        .collect();
    let records = doc
        .get("records")
        .and_then(Json::as_array)
        .ok_or("artifact missing 'records' array")?;
    for rec in records {
        if rec
            .get("callback_status")
            .is_some_and(|v| v.is_str("verified"))
        {
            let tuple_sha = rec
                .get("destination_tuple_sha256")
                .and_then(Json::as_pystr)
                .and_then(pyjson::PyStr::to_utf8)
                .ok_or("artifact verified record missing destination_tuple_sha256")?;
            if !valid_tuples.contains(tuple_sha.as_str()) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn artifact_verify_status(
    integrity_valid: bool,
    live_eval_matches: bool,
    callbacks_fresh: bool,
    payment_status: &str,
) -> (&'static str, &'static str, &'static str) {
    if !integrity_valid || !live_eval_matches || !callbacks_fresh {
        (
            "BLOCKED",
            if integrity_valid { "VALID" } else { "INVALID" },
            "Artifact digests, live control re-evaluation or callback freshness failed; workpaper is stale or tampered.",
        )
    } else if payment_status == "PASS" {
        (
            "PASS",
            "VALID",
            "Artifact integrity valid, live controls match, callbacks fresh and preserved payment control status is PASS.",
        )
    } else if payment_status == "REVIEW" {
        (
            "REVIEW",
            "VALID",
            "Artifact integrity valid, live controls match and fresh, but preserved payment control status is REVIEW; review flags remain.",
        )
    } else {
        (
            "BLOCKED",
            "VALID",
            "Artifact integrity valid and live controls match, but preserved payment control status is BLOCKED; blocking hold active.",
        )
    }
}

struct LiveVerifyInputs<'a> {
    doc: &'a Json,
    batch_date_ord: i32,
    aba_raw: &'a str,
    baseline_raw: &'a str,
    callbacks_raw: Option<&'a str>,
}

fn check_input_digests(inp: &LiveVerifyInputs<'_>, digest_key: &str) -> (bool, bool, bool) {
    let doc = inp.doc;
    let (live_aba, live_base) = (
        compute_file_sha256(digest_key, inp.aba_raw),
        crate::sha256(inp.baseline_raw.as_bytes()),
    );
    let live_cb = inp
        .callbacks_raw
        .map(|raw| compute_file_sha256(digest_key, raw));
    let aba_match = doc.get("aba_sha256").is_some_and(|v| v.is_str(&live_aba));
    let base_match = doc
        .get("baseline_sha256")
        .is_some_and(|v| v.is_str(&live_base));
    let cb_match = match (&live_cb, doc.get("callbacks_sha256")) {
        (None, Some(Json::Null)) => true,
        (Some(h), Some(v)) => v.is_str(h),
        _ => false,
    };
    (aba_match, base_match, cb_match)
}

fn check_live_snapshot(
    inp: &LiveVerifyInputs<'_>,
    payment_status: &str,
    doc_body_sha: &str,
    verify_as_of_utc: &str,
    as_of_utc_secs: i64,
) -> Result<(bool, bool, bool)> {
    let live_now = run_from_strs(
        inp.aba_raw,
        inp.baseline_raw,
        inp.callbacks_raw,
        Some(verify_as_of_utc),
    )?;
    let (_, _, live_body_sha) = recompute_artifact_digests(&live_now.json)?;
    let live_eval_matches =
        live_body_sha == doc_body_sha && live_now.json.at("status").is_str(payment_status);
    let callbacks_fresh = match inp.callbacks_raw {
        Some(cb_raw) => check_callbacks_fresh(inp.doc, inp.batch_date_ord, cb_raw, as_of_utc_secs)?,
        None => true,
    };
    let art_as_of = inp
        .doc
        .get("verification_as_of_utc")
        .and_then(Json::as_pystr)
        .and_then(pyjson::PyStr::to_utf8)
        .unwrap_or_default();
    let art_snapshot_valid =
        parse_iso8601_utc(&art_as_of, "verification_as_of_utc", "artifact").is_ok() && {
            let live_art = run_from_strs(
                inp.aba_raw,
                inp.baseline_raw,
                inp.callbacks_raw,
                Some(&art_as_of),
            )?;
            live_art
                .json
                .at("result_sha256")
                .as_pystr()
                .and_then(pyjson::PyStr::to_utf8)
                .is_some_and(|h| inp.doc.get("result_sha256").is_some_and(|v| v.is_str(&h)))
        };
    Ok((art_snapshot_valid, live_eval_matches, callbacks_fresh))
}

struct VerifyArtifactReport<'a> {
    status: &'a str,
    integrity_str: &'a str,
    payment_status: &'a str,
    stale: bool,
    aba_match: bool,
    base_match: bool,
    cb_match: bool,
    callbacks_fresh: bool,
    res_match: bool,
    live_eval_matches: bool,
    verify_as_of_scrubbed: &'a str,
    reason: &'a str,
}

fn build_verify_artifact_output(rep: VerifyArtifactReport<'_>) -> PaymentCheckOutput {
    PaymentCheckOutput {
        json: Json::object([
            ("schema_version", Json::int(SCHEMA_VERSION)),
            ("action", Json::str("verify_artifact")),
            ("status", Json::str(rep.status)),
            ("artifact_integrity", Json::str(rep.integrity_str)),
            ("payment_control_status", Json::str(rep.payment_status)),
            ("verified", Json::Bool(rep.status == "PASS")),
            ("stale", Json::Bool(rep.stale)),
            ("aba_sha_matches", Json::Bool(rep.aba_match)),
            ("baseline_sha_matches", Json::Bool(rep.base_match)),
            ("callbacks_sha_matches", Json::Bool(rep.cb_match)),
            ("callbacks_fresh", Json::Bool(rep.callbacks_fresh)),
            ("result_sha_matches", Json::Bool(rep.res_match)),
            ("live_evaluation_matches", Json::Bool(rep.live_eval_matches)),
            (
                "verification_as_of_utc",
                Json::str(rep.verify_as_of_scrubbed),
            ),
            ("reason", Json::str(rep.reason)),
        ]),
        markdown: String::new(),
    }
}

fn evaluate_artifact_live(
    inp: &LiveVerifyInputs<'_>,
    sha_ok: bool,
    art_info: (&str, &str),
    as_of: (&str, i64),
) -> Result<(bool, bool, bool)> {
    if sha_ok {
        return check_live_snapshot(inp, art_info.0, art_info.1, as_of.0, as_of.1);
    }
    Ok((false, false, inp.callbacks_raw.is_none()))
}

fn verify_artifact_from_strs(
    art_raw: &str,
    aba_raw: &str,
    baseline_raw: &str,
    callbacks_raw: Option<&str>,
    as_of: Option<&str>,
) -> Result<PaymentCheckOutput> {
    let doc = pyjson::loads(art_raw).map_err(|_| "invalid payment-check artifact JSON")?;
    check_schema_v1(&doc, "artifact")?;
    let (payment_status, expected_res, doc_body_sha) = recompute_artifact_digests(&doc)?;
    let (as_of_utc_secs, verify_as_of_utc) = resolve_as_of_utc(as_of)?;
    let baseline = parse_baseline(baseline_raw)?;
    let aba = parse_aba(&baseline.digest_key, aba_raw)?;
    let secrets = collect_sensitive_tokens(&aba, &baseline.suppliers);
    let verify_as_of_scrubbed = scrub_text(&verify_as_of_utc, &secrets);
    let res_match = doc
        .get("result_sha256")
        .is_some_and(|v| v.is_str(&expected_res));
    let inp = LiveVerifyInputs {
        doc: &doc,
        batch_date_ord: isodate::ordinal(aba.header.processing_date),
        aba_raw,
        baseline_raw,
        callbacks_raw,
    };
    let (aba_match, base_match, cb_match) = check_input_digests(&inp, &baseline.digest_key);
    let sha_ok = aba_match && base_match && cb_match;
    let (art_ok, live_eval_matches, callbacks_fresh) = evaluate_artifact_live(
        &inp,
        sha_ok,
        (payment_status, &doc_body_sha),
        (&verify_as_of_utc, as_of_utc_secs),
    )?;
    let integrity_valid = sha_ok && res_match && art_ok;
    let stale = !integrity_valid || !live_eval_matches || !callbacks_fresh;
    let (status, integrity_str, reason) = artifact_verify_status(
        integrity_valid,
        live_eval_matches,
        callbacks_fresh,
        payment_status,
    );
    Ok(build_verify_artifact_output(VerifyArtifactReport {
        status,
        integrity_str,
        payment_status,
        stale,
        aba_match,
        base_match,
        cb_match,
        callbacks_fresh,
        res_match,
        live_eval_matches,
        verify_as_of_scrubbed: &verify_as_of_scrubbed,
        reason,
    }))
}

pub fn run_file(cfg: &RunConfig<'_>) -> Result<PaymentCheckOutput> {
    let aba_raw = read_input_no_follow(cfg.aba_path)?;
    let baseline_raw = read_input_no_follow(cfg.baseline_path)?;
    let callbacks_raw = cfg.callbacks_path.map(read_input_no_follow).transpose()?;
    if let Some(art_path) = cfg.verify_artifact {
        if cfg.out_json.is_some() || cfg.out_md.is_some() {
            return Err("--verify-artifact cannot be combined with --out-json or --out-md".into());
        }
        let art_raw = read_input_no_follow(art_path)?;
        return verify_artifact_from_strs(
            &art_raw,
            &aba_raw,
            &baseline_raw,
            callbacks_raw.as_deref(),
            cfg.as_of,
        );
    }
    let (json_dest, md_dest) = resolve_output_paths(cfg.aba_path, cfg.out_json, cfg.out_md)?;
    let _ = resolve_output_paths(cfg.baseline_path, cfg.out_json, cfg.out_md)?;
    if let Some(cb_path) = cfg.callbacks_path {
        let _ = resolve_output_paths(cb_path, cfg.out_json, cfg.out_md)?;
    }
    let output = run_from_strs(&aba_raw, &baseline_raw, callbacks_raw.as_deref(), cfg.as_of)?;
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

    fn key() -> String {
        "ab".repeat(32)
    }

    fn lumbridge_tuple(bsb: &str, account: &str) -> String {
        let (key, title) = (key(), "LUMBRIDGE CIVIL PTY LTD");
        compute_destination_tuple_sha256(&key, "lumbridge civil pty ltd", bsb, account, title)
    }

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

    fn mk_baseline_refs(entries: &[(&str, &str, &str, Option<&str>)]) -> String {
        let arr: Vec<Json> = entries
            .iter()
            .map(|(title, b, a, sref)| {
                let mut obj = Json::object([
                    ("account_title", Json::str(title)),
                    ("bsb", Json::str(b)),
                    ("account_number", Json::str(a)),
                ]);
                if let Some(r) = sref {
                    obj.set("supplier_ref", Json::str(r));
                }
                obj
            })
            .collect();
        pyjson::dumps(
            &Json::object([
                ("schema_version", Json::int(1)),
                ("digest_key", Json::str(&key())),
                ("suppliers", Json::Array(arr)),
            ]),
            true,
        )
    }

    fn mk_baseline_tuple(entries: &[(&str, &str, &str)]) -> String {
        let with_none: Vec<_> = entries.iter().map(|&(t, b, a)| (t, b, a, None)).collect();
        mk_baseline_refs(&with_none)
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
        let ref_base = mk_baseline_refs(&[("Lumbridge Civil Pty Ltd", &b1, &a1, Some("INV-1042"))]);
        let out = run_from_strs(&aba, &ref_base, None, Some("2026-12-09T12:00:00Z")).unwrap();
        assert!(out.json.at("status").is_str("PASS"));
        assert_eq!(out.json.at("hold_active").as_bool(), Some(false));
        assert_eq!(
            out.json
                .at("summary")
                .at("mutable_title_warning_count")
                .as_plain_int(),
            Some(&0.into())
        );
        assert!(!out.markdown.contains("## Supplier Identity Warnings"));
        assert!(out.markdown.contains("None. All payment detail records"));
        assert!(out.markdown.contains(DIGEST_SCOPE_NOTICE));
        assert_no_raw_leaks(&out, &[&b1, &a1, &tb, &ta, &b1.replace('-', "")]);
        let title_only = mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &b1, &a1)]);
        let rev = run_from_strs(&aba, &title_only, None, Some("2026-12-09T12:00:00Z")).unwrap();
        assert!(rev.json.at("status").is_str("REVIEW"));
        assert!(rev.markdown.contains("## Supplier Identity Warnings"));
        assert!(
            rev.json.at("findings").as_array().unwrap()[0]
                .at("code")
                .is_str("MUTABLE_ACCOUNT_TITLE_WARNING")
        );
    }

    #[test]
    fn holds_on_mismatch_and_absent_payee_with_short_account_mask() {
        let (_, b1, a1, tb, ta) = sample_aba();
        let (b2, a2) = (syn_bsb("082", "001"), syn_acct("42", "99"));
        let r1 = dtl_line(
            (&b1, &a1),
            ("N", "53"),
            50_000,
            "LUMBRIDGE CIVIL PTY LTD",
            "P1",
            (&tb, &ta),
        );
        let r2 = dtl_line(
            (&b2, &a2),
            (" ", "13"),
            10_000,
            "FALADOR FREIGHT",
            "A1",
            (&tb, &ta),
        );
        let aba2 = [
            hdr_line("091226"),
            r1,
            r2,
            trl_line(40_000, 50_000, 10_000, 2),
        ]
        .join("\r\n");
        let alt_h = compute_bank_detail_sha256(&key(), &syn_bsb("062", "009"), &a1);
        let sup = Json::object([
            ("payee_key", Json::str("lumbridge civil pty ltd")),
            ("bank_detail_sha256", Json::str(&alt_h)),
        ]);
        let base = pyjson::dumps(
            &Json::object([
                ("schema_version", Json::int(1)),
                ("digest_key", Json::str(&key())),
                ("suppliers", Json::Array(vec![sup])),
            ]),
            true,
        );
        let out = run_from_strs(&aba2, &base, None, Some("2026-12-09T12:00:00Z")).unwrap();
        assert!(
            out.json.at("status").is_str("BLOCKED")
                && out.json.at("hold_active").as_bool() == Some(true)
        );
        let recs = out.json.at("records").as_array().unwrap();
        assert!(
            recs[0].at("account_masked").is_str("***300")
                && recs[1].at("account_masked").is_str("***")
        );
        assert_no_raw_leaks(&out, &[&b1, &a1, &b2, &a2, &tb, &ta]);
    }

    #[test]
    fn holds_when_baseline_is_empty() {
        let (aba, _, _, _, _) = sample_aba();
        let out = run_from_strs(&aba, &mk_baseline_tuple(&[]), None, None).unwrap();
        assert!(out.json.at("status").is_str("BLOCKED"));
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
        let tuple_sha = lumbridge_tuple(&b1, &a1);
        let (aba_sha, base_sha) = (
            compute_file_sha256(&key(), &aba),
            crate::sha256(base.as_bytes()),
        );
        let mut entry = cb_item(
            ("cb-lum-1", "prac_01", false),
            ("2026-12-09T10:00:00+11:00", "2026-12-10T10:00:00+11:00"),
            (&tuple_sha, &aba_sha, &base_sha),
        );
        let spaced = "987 654 321";
        entry.set(
            "note",
            Json::str(&format!("phone check ref {b1} {a1}, was {spaced}")),
        );
        let ok_cb = mk_callbacks(vec![entry]);
        let res = run_from_strs(&aba, &base, Some(&ok_cb), Some("2026-12-09T12:00:00Z")).unwrap();
        assert!(
            res.json.at("status").is_str("REVIEW")
                && res.json.at("hold_active").as_bool() == Some(false)
        );
        let f0 = &res.json.at("findings").as_array().unwrap()[0];
        assert!(
            f0.at("code").is_str(CODE_CALLBACK_VERIFIED)
                && f0
                    .at("attestation_notice")
                    .is_str(CALLBACK_ATTESTATION_NOTICE)
        );
        assert_no_raw_leaks(&res, &[&b1, &a1, &tb, &ta, spaced]);
        let printed = pyjson::pretty(&res.json) + &res.markdown;
        assert!(printed.contains("was *** *** ***"));
        assert!(!printed.contains(&crate::sha256(ok_cb.as_bytes())));
        assert!(printed.contains(&compute_file_sha256(&key(), &ok_cb)));
        let tampered_aba = aba.replace("0000125000", "0000125001");
        let stale = run_from_strs(
            &tampered_aba,
            &base,
            Some(&ok_cb),
            Some("2026-12-09T12:00:00Z"),
        )
        .unwrap();
        assert!(stale.json.at("status").is_str("BLOCKED"));
        assert!(
            stale.json.at("records").as_array().unwrap()[0]
                .at("callback_status")
                .is_str("stale_batch_hash")
        );
    }

    fn assert_cb_cases(aba: &str, base: &str, as_of: &str, cases: Vec<(Vec<Json>, &str)>) {
        for (cbs, expected) in cases {
            let out = run_from_strs(aba, base, Some(&mk_callbacks(cbs)), Some(as_of)).unwrap();
            assert!(out.json.at("status").is_str("BLOCKED"));
            assert!(
                out.json.at("records").as_array().unwrap()[0]
                    .at("callback_status")
                    .is_str(expected),
                "expected {expected}"
            );
        }
    }

    #[test]
    fn callback_rejects_bad_metadata_and_authoritative_revocation() {
        let (aba, b1, a1, _, _) = sample_aba();
        let base = mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &syn_bsb("063", "000"), &a1)]);
        let t = lumbridge_tuple(&b1, &a1);
        let (b, bh) = (
            compute_file_sha256(&key(), &aba),
            crate::sha256(base.as_bytes()),
        );
        let w = ("2026-12-09T10:00:00Z", "2026-12-10T10:00:00Z");
        let mut cross = cb_item(("c2x", "p1", true), w, (&t, &b, &bh));
        cross.set("payee_key", Json::str("other supplier"));
        let cases = vec![
            (
                vec![cb_item(("c1", "", false), w, (&t, &b, &bh))],
                "invalid_metadata",
            ),
            (
                vec![cb_item(("c2", "p1", true), w, (&t, &b, &bh))],
                "revoked",
            ),
            (vec![cross], "revoked"),
            (
                vec![
                    cb_item(("c2b", "p1", false), w, (&t, &b, &bh)),
                    cb_item(("c2a", "p1", true), w, (&t, &b, &bh)),
                ],
                "revoked",
            ),
        ];
        assert_cb_cases(&aba, &base, "2026-12-09T12:00:00Z", cases);
    }

    #[test]
    fn callback_rejects_expired_and_future_timestamps() {
        let (aba, b1, a1, _, _) = sample_aba();
        let base = mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &syn_bsb("063", "000"), &a1)]);
        let t = lumbridge_tuple(&b1, &a1);
        let (b, bh) = (
            compute_file_sha256(&key(), &aba),
            crate::sha256(base.as_bytes()),
        );
        let past = ("2026-12-08T10:00:00Z", "2026-12-08T12:00:00Z");
        let rev = ("2026-12-10T10:00:00Z", "2026-12-09T18:00:00Z");
        let stale_as_of = ("2026-12-09T08:00:00Z", "2026-12-09T11:00:00Z");
        let future = ("2026-12-09T14:00:00Z", "2026-12-10T10:00:00Z");
        let cases = vec![
            (
                vec![cb_item(("c3", "p1", false), past, (&t, &b, &bh))],
                "expired_callback",
            ),
            (
                vec![cb_item(("c4", "p1", false), rev, (&t, &b, &bh))],
                "expired_callback",
            ),
            (
                vec![cb_item(("c4b", "p1", false), stale_as_of, (&t, &b, &bh))],
                "expired_callback",
            ),
            (
                vec![cb_item(("c4c", "p1", false), future, (&t, &b, &bh))],
                "future_callback",
            ),
        ];
        assert_cb_cases(&aba, &base, "2026-12-09T12:00:00Z", cases);
    }

    #[test]
    fn callback_rejects_conflicts_and_hash_mismatches() {
        let (aba, b1, a1, _, _) = sample_aba();
        let base = mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &syn_bsb("063", "000"), &a1)]);
        let t = lumbridge_tuple(&b1, &a1);
        let (b, bh) = (
            compute_file_sha256(&key(), &aba),
            crate::sha256(base.as_bytes()),
        );
        let w = ("2026-12-09T10:00:00Z", "2026-12-10T10:00:00Z");
        let (z, f) = ("0".repeat(64), "f".repeat(64));
        assert_cb_cases(
            &aba,
            &base,
            "2026-12-09T12:00:00Z",
            vec![
                (
                    vec![
                        cb_item(("ca", "p1", false), w, (&t, &b, &bh)),
                        cb_item(("cb", "p2", false), w, (&t, &b, &bh)),
                    ],
                    "conflicting_callbacks",
                ),
                (
                    vec![
                        cb_item(("cc", "p1", false), w, (&t, &b, &bh)),
                        cb_item(("cd", "p2", false), w, (&z, &b, &bh)),
                    ],
                    "conflicting_callbacks",
                ),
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
        let out = run_from_strs(&aba, &base, None, Some("2026-12-09T12:00:00Z")).unwrap();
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
        assert!(out.markdown.contains("beta\\`services"));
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
            let err = run_from_strs(bad, &base, None, None).unwrap_err();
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
            let err = run_from_strs(bad, &base, None, None).unwrap_err();
            assert!(
                !err.contains(&b1) && !err.contains(&a1) && !err.contains(&bad_bsb),
                "{i}: {err}"
            );
        }
    }

    #[test]
    fn accepts_compact_bsb_and_consistent_baseline_hash() {
        let (aba, b1, a1, _, _) = sample_aba();
        let compact_base = mk_baseline_refs(&[(
            "Lumbridge Civil Pty Ltd",
            &b1.replace('-', ""),
            &a1,
            Some("INV-1042"),
        )]);
        assert!(
            run_from_strs(&aba, &compact_base, None, Some("2026-12-09T12:00:00Z"))
                .unwrap()
                .json
                .at("status")
                .is_str("PASS")
        );
        let h1 = compute_bank_detail_sha256(&key(), &b1, &a1);
        let sup = Json::object([
            ("payee_key", Json::str("lumbridge civil pty ltd")),
            ("account_title", Json::str("LUMBRIDGE CIVIL PTY LTD")),
            ("bsb", Json::str(&b1)),
            ("account_number", Json::str(&a1)),
            ("bank_detail_sha256", Json::str(&h1)),
            ("supplier_ref", Json::str("INV-1042")),
        ]);
        let match_both = pyjson::dumps(
            &Json::object([
                ("schema_version", Json::int(1)),
                ("digest_key", Json::str(&key())),
                ("suppliers", Json::Array(vec![sup])),
            ]),
            true,
        );
        assert!(run_from_strs(&aba, &match_both, None, Some("2026-12-09T12:00:00Z")).is_ok());
    }

    #[test]
    fn a_baseline_without_a_random_key_is_refused() {
        let (aba, b1, a1, _, _) = sample_aba();
        let base = mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &b1, &a1)]);
        for bad in ["ab".into(), "xy".repeat(32), key().to_uppercase()] {
            let err = run_from_strs(&aba, &base.replace(&key(), &bad), None, None).unwrap_err();
            assert!(err.contains("'digest_key' of 64 lowercase hex"), "{err}");
        }
        let err = run_from_strs(&aba, r#"{"schema_version":1,"suppliers":[]}"#, None, None);
        assert!(err.unwrap_err().contains("openssl rand -hex 32"));
        for bad in [r#""""#, "7", "null"] {
            let base = base.replace(&format!("\"{}\"", key()), bad);
            let err = run_from_strs(&aba, &base, None, None).unwrap_err();
            assert!(err.contains("digest_key"), "{bad}: {err}");
        }
    }

    /// Evidence made by version 1.9.0 has plain digests, which must not pass.
    #[test]
    fn digests_without_the_key_hold_the_payment() {
        let (aba, b1, a1, _, _) = sample_aba();
        let as_of = Some("2026-12-09T12:00:00Z");
        let bank = Json::object([
            ("schema", Json::str("arp.bank_detail.v1")),
            ("bsb", Json::str(&b1)),
            ("account_number", Json::str(&a1)),
        ]);
        let base = pyjson::dumps(
            &Json::object([
                ("schema_version", Json::int(1)),
                ("digest_key", Json::str(&key())),
                (
                    "suppliers",
                    Json::Array(vec![Json::object([
                        ("account_title", Json::str("Lumbridge Civil Pty Ltd")),
                        (
                            "bank_detail_sha256",
                            Json::str(&crate::sha256(pyjson::dumps(&bank, true).as_bytes())),
                        ),
                    ])]),
                ),
            ]),
            true,
        );
        let out = run_from_strs(&aba, &base, None, as_of).unwrap();
        assert!(out.json.at("status").is_str("BLOCKED"));
        assert!(out.markdown.contains("was not made with this digest_key"));

        let base = mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &syn_bsb("063", "000"), &a1)]);
        let callback = cb_item(
            ("cb-old", "prac_01", false),
            ("2026-12-09T10:00:00+11:00", "2026-12-10T10:00:00+11:00"),
            (
                &lumbridge_tuple(&b1, &a1),
                &crate::sha256(aba.as_bytes()),
                &crate::sha256(base.as_bytes()),
            ),
        );
        let out = run_from_strs(&aba, &base, Some(&mk_callbacks(vec![callback])), as_of).unwrap();
        assert!(out.json.at("status").is_str("BLOCKED"));
        let record = &out.json.at("records").as_array().unwrap()[0];
        assert!(record.at("callback_status").is_str("stale_batch_hash"));
    }

    /// Without the key, nothing printed can be matched by trying account numbers.
    #[test]
    fn no_digest_can_be_rebuilt_without_the_key() {
        let (aba, b1, a1, tb, ta) = sample_aba();
        let base = mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &b1, &a1)]);
        let as_of = Some("2026-12-09T12:00:00Z");
        let out = run_from_strs(&aba, &base, None, as_of).unwrap();
        let printed = pyjson::pretty(&out.json) + &out.markdown;
        let bank = |bsb: &str, account: &str| {
            pyjson::dumps(
                &Json::object([
                    ("schema", Json::str("arp.bank_detail.v1")),
                    ("bsb", Json::str(bsb)),
                    ("account_number", Json::str(account)),
                ]),
                true,
            )
        };
        let tuple = pyjson::dumps(
            &Json::object([
                ("schema", Json::str("arp.destination_tuple.v1")),
                ("payee_key", Json::str("lumbridge civil pty ltd")),
                ("bsb", Json::str(&b1)),
                ("account_number", Json::str(&a1)),
                ("account_title", Json::str("LUMBRIDGE CIVIL PTY LTD")),
            ]),
            true,
        );
        for known in [&aba, &bank(&b1, &a1), &bank(&tb, &ta), &tuple] {
            assert!(
                !printed.contains(&crate::sha256(known.as_bytes())),
                "{known}"
            );
            assert!(printed.contains(&hmac_sha256(key().as_bytes(), known.as_bytes())));
        }
        assert!(!printed.contains(&key()));

        // The same details under another key give other digests.
        let other = run_from_strs(&aba, &base.replace(&key(), &"cd".repeat(32)), None, as_of);
        let other = other.unwrap().json;
        assert_ne!(
            pyjson::pretty(other.at("aba_sha256")),
            pyjson::pretty(out.json.at("aba_sha256"))
        );
        for field in [
            "bank_detail_sha256",
            "destination_tuple_sha256",
            "trace_bank_detail_sha256",
        ] {
            let first =
                |doc: &Json| pyjson::pretty(doc.at("records").as_array().unwrap()[0].at(field));
            assert_ne!(first(&other), first(&out.json), "{field}");
        }
    }

    #[test]
    fn rejects_malformed_baseline_and_callback_schemas() {
        let (aba, b1, a1, _, _) = sample_aba();
        let h1 = compute_bank_detail_sha256(&key(), &b1, &a1);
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
            &format!(
                r#"{{"schema_version":1,"suppliers":[{{"payee_key":"a","bank_detail_sha256":"{h1}","supplier_ref":"S1"}},{{"payee_key":"b","bank_detail_sha256":"{h1}","supplier_ref":"s1"}}]}}"#
            ),
        ] {
            // Give each a key, so that it is refused for its own fault.
            let bad_base = &bad_base.replacen('{', &format!(r#"{{"digest_key":"{}","#, key()), 1);
            let err = run_from_strs(&aba, bad_base, None, None).expect_err("bad base");
            assert!(!err.contains("digest_key"), "{err}");
            assert!(!err.contains(&b1) && !err.contains(&a1), "{err}");
        }
        let valid_base = mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &b1, &a1)]);
        assert!(run_from_strs(&aba, &valid_base, Some("not json"), None).is_err());
    }

    #[test]
    fn rejects_malformed_callback_schemas_and_injections() {
        let (aba, b1, a1, _, _) = sample_aba();
        let valid_base = mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &b1, &a1)]);
        let long_id = "a".repeat(129);
        for bad_cb in [
            r#"{"schema_version":2,"confirmations":[]}"#.to_string(),
            r#"{"schema_version":1}"#.to_string(),
            r#"{"schema_version":1,"confirmations":[1]}"#.to_string(),
            r#"{"schema_version":1,"confirmations":[{}]}"#.to_string(),
            r#"{"schema_version":1,"confirmations":[{"callback_id":"cb <script>"}]}"#.to_string(),
            format!(r#"{{"schema_version":1,"confirmations":[{{"callback_id":"{long_id}"}}]}}"#),
            r#"{"schema_version":1,"confirmations":[{"callback_id":"cb[1](x)"}]}"#.to_string(),
            r#"{"schema_version":1,"confirmations":[{"callback_id":"https://evil.example/cb"}]}"#.to_string(),
            r#"{"schema_version":1,"confirmations":[{"callback_id":"c1"}]}"#.to_string(),
            r#"{"schema_version":1,"confirmations":[{"callback_id":"c1","revoked":false}]}"#.to_string(),
            r#"{"schema_version":1,"confirmations":[{"callback_id":"c1","revoked":false,"payee_key":"a"}]}"#.to_string(),
            r#"{"schema_version":1,"confirmations":[{"callback_id":"c1","revoked":false,"payee_key":"a","timestamp":"2026-12-09T10:00:00Z"}]}"#.to_string(),
            r#"{"schema_version":1,"confirmations":[{"callback_id":"c1","revoked":false,"payee_key":"a","timestamp":"2026-12-09T10:00:00Z","expires_at":"2026-12-10T10:00:00Z","practitioner":123}]}"#.to_string(),
            r#"{"schema_version":1,"confirmations":[{"callback_id":"c1","revoked":false,"payee_key":"a","timestamp":"2026-12-09T10:00:00Z","expires_at":"2026-12-10T10:00:00Z","practitioner":"https://prac"}]}"#.to_string(),
            r#"{"schema_version":1,"confirmations":[{"callback_id":"dup","revoked":false,"payee_key":"a","timestamp":"2026-12-09T10:00:00Z","expires_at":"2026-12-10T10:00:00Z"},{"callback_id":"DUP","revoked":false,"payee_key":"b","timestamp":"2026-12-09T10:00:00Z","expires_at":"2026-12-10T10:00:00Z"}]}"#.to_string(),
        ] {
            assert!(run_from_strs(&aba, &valid_base, Some(&bad_cb), None).is_err(), "{bad_cb}");
        }
    }

    fn base_run_cfg<'a>(p_aba: &'a Path, p_base: &'a Path) -> RunConfig<'a> {
        RunConfig {
            aba_path: p_aba,
            baseline_path: p_base,
            callbacks_path: None,
            out_json: None,
            out_md: None,
            as_of: None,
            verify_artifact: None,
        }
    }

    #[test]
    fn writes_json_and_md_atomically_and_resolves_as_of() {
        let (aba, b1, a1, _, _) = sample_aba();
        let base = mk_baseline_refs(&[("Lumbridge Civil Pty Ltd", &b1, &a1, Some("INV-1042"))]);
        let dir = TempDir::new();
        let (p_aba, p_base, p_cb, p_j, p_m) = (
            dir.join("b.aba"),
            dir.join("base.json"),
            dir.join("cb.json"),
            dir.join("out.json"),
            dir.join("out.md"),
        );
        fs::write(&p_aba, &aba).unwrap();
        fs::write(&p_base, &base).unwrap();
        fs::write(&p_cb, mk_callbacks(vec![])).unwrap();
        let cfg = RunConfig {
            callbacks_path: Some(&p_cb),
            out_json: Some(&p_j),
            out_md: Some(&p_m),
            ..base_run_cfg(&p_aba, &p_base)
        };
        assert!(run_file(&cfg).unwrap().json.at("status").is_str("PASS"));
        assert!(fs::read_to_string(&p_j).unwrap().contains("\"PASS\""));
        assert!(
            fs::read_to_string(&p_m)
                .unwrap()
                .contains("# ABA Payment Check")
        );
        assert!(run_file(&base_run_cfg(&p_aba, &p_base)).is_ok());
    }

    #[test]
    fn run_file_rejects_output_collisions_and_verify_with_outputs() {
        let (aba, b1, a1, _, _) = sample_aba();
        let base = mk_baseline_refs(&[("Lumbridge Civil Pty Ltd", &b1, &a1, Some("INV-1042"))]);
        let dir = TempDir::new();
        let (p_aba, p_base, p_cb, p_j) = (
            dir.join("b.aba"),
            dir.join("base.json"),
            dir.join("cb.json"),
            dir.join("out.json"),
        );
        fs::write(&p_aba, &aba).unwrap();
        fs::write(&p_base, &base).unwrap();
        fs::write(&p_cb, mk_callbacks(vec![])).unwrap();
        let cfg = base_run_cfg(&p_aba, &p_base);
        assert!(
            run_file(&RunConfig {
                out_json: Some(&p_aba),
                ..cfg
            })
            .is_err()
        );
        assert!(
            run_file(&RunConfig {
                callbacks_path: Some(&p_cb),
                out_json: Some(&p_cb),
                ..cfg
            })
            .is_err()
        );
        assert!(
            run_file(&RunConfig {
                verify_artifact: Some(&p_j),
                out_json: Some(&p_j),
                ..cfg
            })
            .is_err()
        );
        assert!(
            run_file(&RunConfig {
                verify_artifact: Some(&p_j),
                out_md: Some(&p_j),
                ..cfg
            })
            .is_err()
        );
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
            assert!(
                !parse_iso8601_utc(bad_ts, "timestamp", "unit")
                    .unwrap_err()
                    .contains(bad_ts)
            );
        }
        let cb_utf8 = mk_callbacks(vec![cb_item(
            ("c-utf8", "p1", false),
            (
                "2026-12-09T1\u{00e9}:00:00+11:00",
                "2026-12-10T1\u{00e9}:00:00Z",
            ),
            (&"0".repeat(64), &"0".repeat(64), &"0".repeat(64)),
        )]);
        assert!(
            !run_from_strs(&aba, &valid_base, Some(&cb_utf8), None)
                .unwrap_err()
                .contains('\u{00e9}')
        );
        assert!(
            system_time_to_utc(std::time::UNIX_EPOCH - std::time::Duration::from_secs(1)).is_err()
        );
        assert!(
            system_time_to_utc(
                std::time::UNIX_EPOCH + std::time::Duration::from_secs(400_000_000_000)
            )
            .is_err()
        );
    }

    #[test]
    fn scrubs_header_user_id_and_embedded_short_accounts() {
        let (_, b1, a1, tb, ta) = sample_aba();
        let uid = b1.replace('-', "");
        let h = format!(
            "0{:17}01WBC{:7}{:<26}{uid}{:<12}091226{:40}",
            "", "", "VARROCK VENTURES PTY LTD", "SUPPLIERS", ""
        );
        let d = dtl_line(
            (&b1, &a1),
            (" ", "50"),
            125_000,
            "LUMBRIDGE CIVIL PTY LTD",
            "INVAB42X",
            (&tb, &ta),
        );
        let aba_uid = [h, d, trl_line(125_000, 125_000, 0, 1)].join("\n");
        let b2 = syn_bsb("064", "999");
        let c2 = b2.replace('-', "");
        let base = mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &b2, "Ab42")]);
        let out = run_from_strs(&aba_uid, &base, None, Some("2026-12-09T15:00:00Z")).unwrap();
        assert!(out.json.at("header").at("user_id").is_str("***"));
        let rec = &out.json.at("records").as_array().unwrap()[0];
        assert!(rec.at("lodgement_ref").is_str("INV***X"));
        assert_no_raw_leaks(
            &out,
            &[&b1, &a1, &tb, &ta, &uid, &b2, &c2, "ab42", "Ab42", "AB42"],
        );
    }

    #[test]
    fn scrubs_baseline_only_mixed_case_and_callback_fields() {
        let (aba, b1, a1, tb, ta) = sample_aba();
        let b2 = syn_bsb("064", "999");
        let c2 = b2.replace('-', "");
        let base = mk_baseline_tuple(&[
            ("Lumbridge Civil Pty Ltd", &b2, "Ab42"),
            ("Varrock Unseen", &b2, "Zc8812"),
        ]);
        let t = lumbridge_tuple(&b1, &a1);
        let (b, bh) = (
            compute_file_sha256(&key(), &aba),
            crate::sha256(base.as_bytes()),
        );
        let mut entry = cb_item(
            (&format!("cb-{b2}-AB42"), &format!("prac-{b2}-ab42"), false),
            ("2026-12-09T09:00:00-05:00", "2026-12-10T10:00:00+10:00"),
            (&t, &b, &bh),
        );
        entry.set("note", Json::str("checked INVab42x and refZC8812ok"));
        let out = run_from_strs(
            &aba,
            &base,
            Some(&mk_callbacks(vec![entry])),
            Some("2026-12-09T15:00:00Z"),
        )
        .unwrap();
        let rec = &out.json.at("records").as_array().unwrap()[0];
        assert!(rec.at("callback_id").is_str("cb-***-***"));
        assert!(rec.at("callback_practitioner").is_str("prac-***-***"));
        assert!(
            rec.at("callback_note")
                .is_str("checked INV***x and ref***ok")
        );
        assert_no_raw_leaks(
            &out,
            &[
                &b1, &a1, &tb, &ta, &b2, &c2, "ab42", "Ab42", "AB42", "Zc8812", "ZC8812",
            ],
        );
        assert_eq!(replace_ascii_ci("ab", ""), "ab");
        assert_eq!(replace_ascii_ci("abc", "\u{00e9}"), "abc");
    }

    fn mk_identity_base(b1: &str, a1: &str, sref: Option<&str>, prefix: Option<&str>) -> String {
        let mut obj = Json::object([
            ("account_title", Json::str("Lumbridge Civil Pty Ltd")),
            ("bsb", Json::str(b1)),
            ("account_number", Json::str(a1)),
        ]);
        if let Some(r) = sref {
            obj.set("supplier_ref", Json::str(r));
            obj.set("supplier_id", Json::str(r));
        }
        if let Some(p) = prefix {
            obj.set("expected_lodgement_prefix", Json::str(p));
        }
        pyjson::dumps(
            &Json::object([
                ("schema_version", Json::int(1)),
                ("digest_key", Json::str(&key())),
                ("suppliers", Json::Array(vec![obj])),
            ]),
            true,
        )
    }

    #[test]
    fn verifies_supplier_ref_and_holds_on_identity_mismatch() {
        let (aba, b1, a1, _, _) = sample_aba();
        let as_of = Some("2026-12-09T12:00:00Z");
        let ok = run_from_strs(
            &aba,
            &mk_identity_base(&b1, &a1, Some("INV-1042"), Some("inv-")),
            None,
            as_of,
        )
        .unwrap();
        assert!(ok.json.at("status").is_str("PASS"));
        let prefix_only = run_from_strs(
            &aba,
            &mk_identity_base(&b1, &a1, None, Some("inv-")),
            None,
            as_of,
        )
        .unwrap();
        assert!(prefix_only.json.at("status").is_str("REVIEW"));
        let bad_prefix = run_from_strs(
            &aba,
            &mk_identity_base(&b1, &a1, None, Some("other-")),
            None,
            as_of,
        )
        .unwrap();
        assert!(bad_prefix.json.at("status").is_str("BLOCKED"));
        let hold = run_from_strs(
            &aba,
            &mk_identity_base(&b1, &a1, Some("INV-104"), None),
            None,
            as_of,
        )
        .unwrap();
        assert!(hold.json.at("status").is_str("BLOCKED"));
        let f0 = &hold.json.at("findings").as_array().unwrap()[0];
        assert!(
            f0.at("code").is_str(CODE_HOLD_BANK_DETAIL_CHANGE)
                && f0.at("subcode").is_str(CODE_SUPPLIER_IDENTITY_MISMATCH)
        );
        assert!(lodgement_matches_ref("x inv-1042", "inv-1042"));
        assert!(!lodgement_matches_ref("xinv-1042", "inv-1042"));
        assert!(!lodgement_matches_ref("sup-1-a", "sup-1"));
        assert!(!lodgement_matches_ref("sup-1_b", "sup-1"));
        assert!(lodgement_matches_ref("sup-1", "sup-1"));
    }

    #[test]
    fn blocks_baseline_match_on_revoked_callback_and_ambiguous_supplier_refs() {
        let (aba, b1, a1, tb, ta) = sample_aba();
        let ref_base = mk_baseline_refs(&[
            ("Lumbridge Civil Pty Ltd", &b1, &a1, Some("INV-1042")),
            (
                "Falador Freight",
                &syn_bsb("063", "000"),
                "556677",
                Some("SUP-2"),
            ),
        ]);
        let t = lumbridge_tuple(&b1, &a1);
        let (b, bh) = (
            compute_file_sha256(&key(), &aba),
            crate::sha256(ref_base.as_bytes()),
        );
        let w = ("2026-12-09T10:00:00Z", "2026-12-10T10:00:00Z");
        let cb_rev = mk_callbacks(vec![cb_item(("cb-r", "p1", true), w, (&t, &b, &bh))]);
        let blocked =
            run_from_strs(&aba, &ref_base, Some(&cb_rev), Some("2026-12-09T12:00:00Z")).unwrap();
        assert!(
            blocked.json.at("status").is_str("BLOCKED")
                && blocked.json.at("hold_active").as_bool() == Some(true)
        );
        let ambig_aba = [
            hdr_line("091226"),
            dtl_line(
                (&b1, &a1),
                (" ", "50"),
                100,
                "LUMBRIDGE CIVIL PTY LTD",
                "INV-1042 SUP-2",
                (&tb, &ta),
            ),
            trl_line(100, 100, 0, 1),
        ]
        .join("\n");
        let ambig =
            run_from_strs(&ambig_aba, &ref_base, None, Some("2026-12-09T12:00:00Z")).unwrap();
        assert!(ambig.json.at("status").is_str("BLOCKED"));
        let f0 = &ambig.json.at("findings").as_array().unwrap()[0];
        assert!(f0.at("subcode").is_str(CODE_SUPPLIER_IDENTITY_MISMATCH));
    }

    fn run_unknown_payee_with_cb(
        ref_base: &str,
        b1: &str,
        a1: &str,
        tb: &str,
        ta: &str,
        lodg: &str,
    ) -> PaymentCheckOutput {
        let d = dtl_line(
            (b1, a1),
            (" ", "50"),
            100,
            "UNKNOWN NEW SUPPLIER",
            lodg,
            (tb, ta),
        );
        let aba = [hdr_line("091226"), d, trl_line(100, 100, 0, 1)].join("\n");
        let t = compute_destination_tuple_sha256(
            &key(),
            "unknown new supplier",
            b1,
            a1,
            "UNKNOWN NEW SUPPLIER",
        );
        let (b, bh) = (
            compute_file_sha256(&key(), &aba),
            crate::sha256(ref_base.as_bytes()),
        );
        let mut e = cb_item(
            ("cb-ambig", "p1", false),
            ("2026-12-09T10:00:00Z", "2026-12-10T10:00:00Z"),
            (&t, &b, &bh),
        );
        e.set("payee_key", Json::str("unknown new supplier"));
        run_from_strs(
            &aba,
            ref_base,
            Some(&mk_callbacks(vec![e])),
            Some("2026-12-09T12:00:00Z"),
        )
        .unwrap()
    }

    #[test]
    fn holds_absent_payee_on_ambiguous_supplier_ref_even_with_callback() {
        let (_, b1, a1, tb, ta) = sample_aba();
        let ref_base = mk_baseline_refs(&[
            ("Lumbridge Civil Pty Ltd", &b1, &a1, Some("SUP-1")),
            (
                "Falador Freight Pty Ltd",
                &syn_bsb("063", "000"),
                "556677",
                Some("SUP-2"),
            ),
        ]);
        let rev = run_unknown_payee_with_cb(&ref_base, &b1, &a1, &tb, &ta, "INV-CLEAN");
        assert!(rev.json.at("status").is_str("REVIEW"));
        let out = run_unknown_payee_with_cb(&ref_base, &b1, &a1, &tb, &ta, "SUP-1 SUP-2");
        assert!(
            out.json.at("status").is_str("BLOCKED")
                && out.json.at("hold_active").as_bool() == Some(true)
        );
        let f0 = &out.json.at("findings").as_array().unwrap()[0];
        assert!(
            f0.at("code").is_str(CODE_HOLD_BANK_DETAIL_CHANGE)
                && f0.at("subcode").is_str(CODE_SUPPLIER_IDENTITY_MISMATCH)
        );
    }

    #[test]
    fn scrubs_hyphenated_compact_accounts_reel_date_and_timestamps() {
        let (b1, tb, ta) = (
            syn_bsb("062", "000"),
            syn_bsb("032", "001"),
            syn_acct("990", "880770"),
        );
        let dtl = dtl_line(
            (&b1, "12-3456"),
            (" ", "50"),
            100,
            "LUMBRIDGE CIVIL PTY LTD",
            "REF123456X",
            (&tb, &ta),
        );
        let aba_h = [hdr_line("091226"), dtl, trl_line(100, 100, 0, 1)].join("\n");
        let base_h = mk_baseline_tuple(&[
            ("Lumbridge Civil Pty Ltd", &syn_bsb("063", "000"), "12-09"),
            ("Varrock Reel", &syn_bsb("064", "000"), "01"),
        ]);
        let t = compute_destination_tuple_sha256(
            &key(),
            "lumbridge civil pty ltd",
            &b1,
            "12-3456",
            "LUMBRIDGE CIVIL PTY LTD",
        );
        let (b, bh) = (
            compute_file_sha256(&key(), &aba_h),
            crate::sha256(base_h.as_bytes()),
        );
        let entry = cb_item(
            ("cb-123456", "p1", false),
            ("2026-12-09T10:00:00Z", "2026-12-10T10:00:00Z"),
            (&t, &b, &bh),
        );
        let out = run_from_strs(
            &aba_h,
            &base_h,
            Some(&mk_callbacks(vec![entry])),
            Some("2026-12-09T11:00:00Z"),
        )
        .unwrap();
        let hdr = out.json.at("header");
        assert!(
            hdr.at("reel_sequence").is_str("***")
                && hdr.at("processing_date_iso").is_str("2026-***")
        );
        let rec = &out.json.at("records").as_array().unwrap()[0];
        assert!(rec.at("callback_timestamp").is_str("2026-***T10:00:00Z"));
        assert_no_raw_leaks(&out, &["12-3456", "123456", "12-09", "1209"]);
    }

    #[test]
    fn escapes_markdown_metacharacters_in_titles_and_refs() {
        let (b1, a1, tb, ta) = (
            syn_bsb("062", "000"),
            syn_acct("100", "200300"),
            syn_bsb("032", "001"),
            syn_acct("990", "880770"),
        );
        let aba_md = [
            hdr_line("091226"),
            dtl_line(
                (&b1, &a1),
                (" ", "50"),
                100,
                "A *_[<|>]_\\` LTD",
                "R ~(a):~ `1",
                (&tb, &ta),
            ),
            trl_line(100, 100, 0, 1),
        ]
        .join("\n");
        let base_md = mk_baseline_tuple(&[("A *_[<|>]_\\` LTD", &b1, &a1)]);
        let out = run_from_strs(&aba_md, &base_md, None, Some("2026-12-09T12:00:00Z")).unwrap();
        assert!(
            out.markdown
                .contains("a \\*\\_\\[\\<\\|\\>\\]\\_\\\\\\` ltd")
        );
        assert!(out.markdown.contains("R \\~\\(a\\)\\:\\~ \\`1"));
        assert_eq!(
            md_escape("~~strike~~ https://evil.example \u{202E}rtl\n\t"),
            "\\~\\~strike\\~\\~ https\\://evil\\.example  rtl  "
        );
    }

    #[test]
    fn escapes_entities_and_autolink_domains_in_markdown() {
        assert_eq!(
            md_escape("&rlm; &#x202e; www.evil.example user@evil.example"),
            "\\&rlm; \\&#x202e; www\\.evil\\.example user\\@evil\\.example"
        );
        let (_, b1, a1, tb, ta) = sample_aba();
        let dtl = dtl_line(
            (&b1, &a1),
            (" ", "50"),
            100,
            "WWW.EVIL.EXAMPLE &rlm; &#x202e;",
            "user@evil.example",
            (&tb, &ta),
        );
        let aba_e = [hdr_line("091226"), dtl, trl_line(100, 100, 0, 1)].join("\n");
        let base_e = mk_baseline_tuple(&[("WWW.EVIL.EXAMPLE &rlm; &#x202e;", &b1, &a1)]);
        let out_e = run_from_strs(&aba_e, &base_e, None, Some("2026-12-09T12:00:00Z")).unwrap();
        assert!(
            out_e
                .markdown
                .contains("www\\.evil\\.example \\&rlm; \\&#x202e;")
        );
        assert!(out_e.markdown.contains("user\\@evil\\.example"));
    }

    #[test]
    fn verifies_artifact_digests_and_detects_tampering() {
        let (aba, b1, a1, _, _) = sample_aba();
        let base = mk_baseline_refs(&[("Lumbridge Civil Pty Ltd", &b1, &a1, Some("INV-1042"))]);
        let out = run_from_strs(&aba, &base, None, Some("2026-12-09T12:00:00Z")).unwrap();
        let art = pyjson::pretty(&out.json);
        let ok = verify_artifact_from_strs(&art, &aba, &base, None, Some("2026-12-09T12:00:00Z"))
            .unwrap();
        assert!(
            ok.json.at("status").is_str("PASS") && ok.json.at("artifact_integrity").is_str("VALID")
        );
        assert!(
            ok.json.at("payment_control_status").is_str("PASS")
                && ok.json.at("verified").as_bool() == Some(true)
        );
        for tamper in [
            art.replacen("\"PASS\"", "\"REVIEW\"", 1),
            art.replacen("301500", "301501", 1),
            art.replacen("review aid only", "auto-release ok", 1),
            art.replacen("evidence integrity only", "authorises all payments", 1),
            art.replacen("2026-12-09T12:00:00Z", "2026-12-09T12:00:01Z", 1),
        ] {
            let bad = verify_artifact_from_strs(&tamper, &aba, &base, None, None).unwrap();
            assert!(
                bad.json.at("status").is_str("BLOCKED")
                    && bad.json.at("artifact_integrity").is_str("INVALID")
            );
            assert!(
                bad.json.at("result_sha_matches").as_bool() == Some(false)
                    && bad.json.at("stale").as_bool() == Some(true)
            );
        }
        let stale_cb = verify_artifact_from_strs(&art, &aba, &base, Some("{}"), None).unwrap();
        assert!(
            stale_cb.json.at("status").is_str("BLOCKED")
                && stale_cb.json.at("callbacks_sha_matches").as_bool() == Some(false)
        );
    }

    #[test]
    fn verifies_artifact_preserves_blocked_status() {
        let (aba, _, a1, _, _) = sample_aba();
        let alt_base =
            mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &syn_bsb("063", "000"), &a1)]);
        let blocked = run_from_strs(&aba, &alt_base, None, Some("2026-12-09T12:00:00Z")).unwrap();
        let blk_v =
            verify_artifact_from_strs(&pyjson::pretty(&blocked.json), &aba, &alt_base, None, None)
                .unwrap();
        assert!(
            blk_v.json.at("status").is_str("BLOCKED")
                && blk_v.json.at("artifact_integrity").is_str("VALID")
        );
        assert!(
            blk_v.json.at("payment_control_status").is_str("BLOCKED")
                && blk_v.json.at("verified").as_bool() == Some(false)
        );
    }

    #[test]
    fn verifies_artifact_callback_expiry_and_preserves_review_status() {
        let (aba, b1, a1, _, _) = sample_aba();
        let alt_base =
            mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &syn_bsb("063", "000"), &a1)]);
        let t = lumbridge_tuple(&b1, &a1);
        let (b, bh) = (
            compute_file_sha256(&key(), &aba),
            crate::sha256(alt_base.as_bytes()),
        );
        let cb = mk_callbacks(vec![cb_item(
            ("cb1", "p1", false),
            ("2026-12-09T10:00:00Z", "2026-12-10T10:00:00Z"),
            (&t, &b, &bh),
        )]);
        let rev = run_from_strs(&aba, &alt_base, Some(&cb), Some("2026-12-09T12:00:00Z")).unwrap();
        let rev_art = pyjson::pretty(&rev.json);
        let rev_fresh = verify_artifact_from_strs(
            &rev_art,
            &aba,
            &alt_base,
            Some(&cb),
            Some("2026-12-09T12:00:00Z"),
        )
        .unwrap();
        assert!(
            rev_fresh.json.at("status").is_str("REVIEW")
                && rev_fresh.json.at("callbacks_fresh").as_bool() == Some(true)
        );
        let rev_exp = verify_artifact_from_strs(
            &rev_art,
            &aba,
            &alt_base,
            Some(&cb),
            Some("2026-12-11T00:00:00Z"),
        )
        .unwrap();
        assert!(
            rev_exp.json.at("status").is_str("BLOCKED")
                && rev_exp.json.at("callbacks_fresh").as_bool() == Some(false)
        );
        assert!(
            rev_exp.json.at("stale").as_bool() == Some(true)
                && rev_exp.json.at("artifact_integrity").is_str("VALID")
        );
    }

    #[test]
    fn verifies_artifact_with_callbacks_and_rejects_missing_fields() {
        let (aba, b1, a1, _, _) = sample_aba();
        let base = mk_baseline_refs(&[("Lumbridge Civil Pty Ltd", &b1, &a1, Some("INV-1042"))]);
        let cb = mk_callbacks(vec![]);
        let out = run_from_strs(&aba, &base, Some(&cb), Some("2026-12-09T12:00:00Z")).unwrap();
        let art = pyjson::pretty(&out.json);
        let ok =
            verify_artifact_from_strs(&art, &aba, &base, Some(&cb), Some("2026-12-09T12:00:00Z"))
                .unwrap();
        assert!(
            ok.json.at("status").is_str("PASS")
                && ok.json.at("callbacks_sha_matches").as_bool() == Some(true)
        );
        let missing_cb = verify_artifact_from_strs(&art, &aba, &base, None, None).unwrap();
        assert!(
            missing_cb.json.at("status").is_str("BLOCKED")
                && missing_cb.json.at("callbacks_sha_matches").as_bool() == Some(false)
        );
        let mut crafted = out.json.clone();
        crafted.set(
            "records",
            Json::Array(vec![Json::object([(
                "callback_status",
                Json::str("verified"),
            )])]),
        );
        assert!(check_callbacks_fresh(&crafted, 0, &cb, 0).is_err());
        for bad in [
            "bad",
            r#"{"schema_version":1}"#,
            r#"{"schema_version":1,"status":"PASS"}"#,
            r#"{"schema_version":1,"status":"OVERRIDE_OK","hold_active":false,"review_notice":"r","digest_scope_notice":"d","verification_as_of_utc":"2026-12-09T12:00:00Z","aba_sha256":"a","baseline_sha256":"b"}"#,
            r#"{"schema_version":1,"status":"PASS","hold_active":false,"review_notice":"r","digest_scope_notice":"d","verification_as_of_utc":"2026-12-09T12:00:00Z","aba_sha256":"a","baseline_sha256":"b"}"#,
        ] {
            let err = verify_artifact_from_strs(bad, &aba, &base, None, None).unwrap_err();
            assert!(!err.contains("OVERRIDE_OK"), "{err}");
        }
    }

    #[test]
    fn rejects_forged_self_signed_artifact() {
        let (aba, _, a1, _, _) = sample_aba();
        let alt_base =
            mk_baseline_tuple(&[("Lumbridge Civil Pty Ltd", &syn_bsb("063", "000"), &a1)]);
        let blocked = run_from_strs(&aba, &alt_base, None, Some("2026-12-09T12:00:00Z")).unwrap();
        let mut added = blocked.json.clone();
        added.set("release_approved", Json::Bool(true));
        let err = verify_artifact_from_strs(&pyjson::pretty(&added), &aba, &alt_base, None, None);
        assert!(
            err.unwrap_err()
                .contains("a field that payment-check does not write")
        );
        let mut forged = blocked.json.clone();
        forged.set("status", Json::str("PASS"));
        forged.set("hold_active", Json::Bool(false));
        let (_, forged_res, _) = recompute_artifact_digests(&forged).unwrap();
        forged.set("result_sha256", Json::str(&forged_res));
        let res = verify_artifact_from_strs(
            &pyjson::pretty(&forged),
            &aba,
            &alt_base,
            None,
            Some("2026-12-09T12:00:00Z"),
        )
        .unwrap();
        assert!(
            res.json.at("status").is_str("BLOCKED")
                && res.json.at("artifact_integrity").is_str("INVALID")
        );
        assert!(
            res.json.at("live_evaluation_matches").as_bool() == Some(false)
                && res.json.at("stale").as_bool() == Some(true)
        );
        for bad_ts in ["bad-ts", "2026-***T12:00:00Z"] {
            let mut bad_as_of = blocked.json.clone();
            bad_as_of.set("verification_as_of_utc", Json::str(bad_ts));
            let (_, bad_res, _) = recompute_artifact_digests(&bad_as_of).unwrap();
            bad_as_of.set("result_sha256", Json::str(&bad_res));
            let bad_v =
                verify_artifact_from_strs(&pyjson::pretty(&bad_as_of), &aba, &alt_base, None, None)
                    .unwrap();
            assert!(
                bad_v.json.at("artifact_integrity").is_str("INVALID")
                    && bad_v.json.at("status").is_str("BLOCKED")
            );
        }
    }

    #[test]
    fn scrubs_sensitive_tokens_in_verify_as_of_utc() {
        let (aba, _, _, _, _) = sample_aba();
        let tok_base = mk_baseline_refs(&[(
            "Lumbridge Civil Pty Ltd",
            &syn_bsb("062", "000"),
            "12-09",
            Some("INV-1042"),
        )]);
        let art = run_from_strs(&aba, &tok_base, None, Some("2026-12-08T12:00:00Z")).unwrap();
        let valid = verify_artifact_from_strs(
            &pyjson::pretty(&art.json),
            &aba,
            &tok_base,
            None,
            Some("2026-12-09T12:00:00Z"),
        )
        .unwrap();
        assert!(
            valid
                .json
                .at("verification_as_of_utc")
                .is_str("2026-***T12:00:00Z")
                && valid.json.at("artifact_integrity").is_str("VALID")
        );
        let art_masked =
            run_from_strs(&aba, &tok_base, None, Some("2026-12-09T12:00:00Z")).unwrap();
        let fail_closed = verify_artifact_from_strs(
            &pyjson::pretty(&art_masked.json),
            &aba,
            &tok_base,
            None,
            Some("2026-12-09T12:00:00Z"),
        )
        .unwrap();
        assert!(
            fail_closed.json.at("artifact_integrity").is_str("INVALID")
                && fail_closed.json.at("status").is_str("BLOCKED")
        );
        assert!(
            !pyjson::dumps(&valid.json, false).contains("12-09")
                && !pyjson::dumps(&fail_closed.json, false).contains("12-09")
        );
    }

    fn naive_scrub(raw: &str, tokens: &[String]) -> String {
        let mut cleaned = raw.to_string();
        for tok in tokens {
            cleaned = replace_ascii_ci(&cleaned, tok);
        }
        redact::credentials(&cleaned)
    }

    #[test]
    fn secret_index_matches_naive_scrub_across_overlaps_utf8_and_stars() {
        let (bsb, bsb_plain, acct) = (
            syn_bsb("062", "000"),
            syn_acct("062", "000"),
            syn_acct("100", "200"),
        );
        let bsb_tokens = [bsb.as_str(), bsb_plain.as_str(), acct.as_str()];
        let utf8_text = format!("é {bsb} café {acct} {bsb_plain}");
        let cases: &[(&[&str], &str)] = &[
            (&["2345", "123"], "12345"),
            (&["1234", "2345"], "12345"),
            (&bsb_tokens, &utf8_text),
            (&["123456"], "ab"),
            (&["abcd", "**e"], "abcde"),
            (&["abc-12", "bc-1"], "ABC-12 and BC-1"),
            (&["", "café", "ab"], "café AB"),
            (&[], bsb.as_str()),
        ];
        for &(raw_tokens, text) in cases {
            let tokens: Vec<String> = raw_tokens.iter().map(|s| (*s).to_string()).collect();
            let index = SecretIndex::new(tokens.clone());
            assert_eq!(
                scrub_text(text, &index),
                naive_scrub(text, &tokens),
                "{text}"
            );
        }
        // Long text with many distinct lengths exercises the substring-scan branch.
        let mut distinct: Vec<String> = (10..35).map(|n| "a".repeat(n)).collect();
        distinct.reverse();
        let long_text = format!("{} {} {}", "z".repeat(700), "A".repeat(20), "z".repeat(700));
        let index = SecretIndex::new(distinct.clone());
        assert_eq!(
            scrub_text(&long_text, &index),
            naive_scrub(&long_text, &distinct)
        );
    }

    fn naive_match_callback<'a>(
        detail: &AbaDetail,
        ctx: &EvalCtx<'a>,
    ) -> (&'static str, Option<&'a CallbackEntry>) {
        let related: Vec<&CallbackEntry> = ctx
            .callbacks
            .iter()
            .filter(|c| {
                c.payee_key == detail.payee_key
                    || c.destination_tuple_sha256 == detail.destination_tuple_sha256
            })
            .collect();
        if related.iter().any(|c| c.revoked) {
            return ("revoked", None);
        }
        let same_tuple = related
            .iter()
            .filter(|c| c.destination_tuple_sha256 == detail.destination_tuple_sha256)
            .count();
        if same_tuple > 1 {
            return ("conflicting_callbacks", None);
        }
        let mut best: Option<(&'static str, u8)> = None;
        let mut verified: Option<&CallbackEntry> = None;
        for cb in related
            .iter()
            .copied()
            .filter(|c| c.payee_key == detail.payee_key)
        {
            match classify_callback(cb, detail, ctx) {
                Ok(()) => verified = Some(cb),
                Err((label, rank)) if best.is_none_or(|(_, r)| rank > r) => {
                    best = Some((label, rank));
                }
                Err(_) => {}
            }
        }
        if let Some(cb) = verified {
            if related
                .iter()
                .filter(|c| c.payee_key == detail.payee_key)
                .count()
                > 1
            {
                return ("conflicting_callbacks", None);
            }
            return ("verified", Some(cb));
        }
        (best.map_or("none", |(label, _)| label), None)
    }

    fn test_detail(payee: &str, tuple: &str) -> AbaDetail {
        let (bsb, acct) = (syn_bsb("062", "000"), syn_acct("100", "200300"));
        let (trace_bsb, trace_acct) = (syn_bsb("032", "001"), syn_acct("990", "880770"));
        AbaDetail {
            line_number: 2,
            record_index: 0,
            bsb,
            account_number: acct,
            indicator: " ".into(),
            tx_code: "50".into(),
            is_credit: true,
            amount_cents: 100,
            account_title: payee.into(),
            payee_key: payee.into(),
            lodgement_ref: "REF".into(),
            trace_bsb,
            trace_account: trace_acct,
            remitter: "REM".into(),
            withholding_tax_cents: 0,
            bank_detail_sha256: "b".repeat(64),
            destination_tuple_sha256: tuple.into(),
            trace_bank_detail_sha256: "c".repeat(64),
        }
    }

    fn test_cb(id: &str, payee: &str, tuple: &str, revoked: bool, exp_ord: i32) -> CallbackEntry {
        CallbackEntry {
            callback_id: id.into(),
            payee_key: payee.into(),
            destination_tuple_sha256: tuple.into(),
            batch_sha256: "1".repeat(64),
            baseline_sha256: "2".repeat(64),
            practitioner: "PRAC".into(),
            timestamp: "2026-12-08T12:00:00Z".into(),
            timestamp_utc_secs: 100,
            expires_at: "2026-12-10T12:00:00Z".into(),
            expires_at_utc_secs: 300,
            expires_at_date_ord: exp_ord,
            revoked,
            note: None,
            metadata_valid: true,
        }
    }

    fn parity_callbacks() -> Vec<CallbackEntry> {
        let mut cbs = vec![
            test_cb("cb-ok", "p-ok", "t-ok", false, 20),
            test_cb("cb-rev-tuple", "other", "t-rev", true, 20),
            test_cb("cb-rev-payee", "p-rev-p", "t-other", true, 20),
            test_cb("cb-dup-t1", "p-t1", "t-dup", false, 20),
            test_cb("cb-dup-t2", "p-t2", "t-dup", false, 20),
            test_cb("cb-dup-p1", "p-dup", "t-p1", false, 20),
            test_cb("cb-dup-p2", "p-dup", "t-p2", false, 5),
            test_cb("cb-inv-p1", "p-inv", "t-inv1", false, 5),
            test_cb("cb-inv-p2", "p-inv", "t-inv2", false, 5),
            test_cb("cb-tuple-only", "other-p", "t-only", false, 20),
        ];
        for i in 0..250 {
            cbs.push(test_cb(
                &format!("cb-{i}"),
                &format!("payee-{i}"),
                &format!("tuple-{i}"),
                false,
                20,
            ));
        }
        cbs
    }

    #[test]
    fn callback_index_matches_naive_scan_across_statuses_and_scale() {
        let cbs = parity_callbacks();
        let baseline = BTreeMap::new();
        let secrets = SecretIndex::new(Vec::new());
        let cb_idx = CallbackIndex::new(&cbs);
        let aba_sha = "1".repeat(64);
        let base_sha = "2".repeat(64);
        let ctx = EvalCtx {
            baseline: &baseline,
            callbacks: &cbs,
            callback_index: &cb_idx,
            aba_sha256: &aba_sha,
            baseline_sha256: &base_sha,
            batch_date_ord: 10,
            as_of_utc_secs: 200,
            secrets: &secrets,
        };
        let details = [
            test_detail("p-ok", "t-ok"),
            test_detail("p-rev", "t-rev"),
            test_detail("p-rev-p", "t-none"),
            test_detail("p-t1", "t-dup"),
            test_detail("p-dup", "t-p1"),
            test_detail("p-inv", "t-inv1"),
            test_detail("diff-p", "t-only"),
            test_detail("payee-249", "tuple-249"),
            test_detail("absent", "absent"),
        ];
        for d in &details {
            let (got_st, got_cb) = match_callback(d, &ctx);
            let (exp_st, exp_cb) = naive_match_callback(d, &ctx);
            assert_eq!(got_st, exp_st);
            assert_eq!(
                got_cb.map(|c| c.callback_id.as_str()),
                exp_cb.map(|c| c.callback_id.as_str())
            );
        }
    }

    #[test]
    fn check_callbacks_fresh_handles_large_valid_and_revoked_batches() {
        let count = 250usize;
        let tuples: Vec<String> = (0..count).map(|i| format!("{i:064x}")).collect();
        let records: Vec<Json> = tuples
            .iter()
            .map(|t| {
                Json::object([
                    ("callback_status", Json::str("verified")),
                    ("destination_tuple_sha256", Json::str(t)),
                ])
            })
            .collect();
        let doc = Json::object([("records", Json::Array(records))]);
        let batch_ord = isodate::ordinal(isodate::Date::new(2026, 12, 9).unwrap());
        let (_, as_of_secs) = parse_iso8601_utc("2026-12-09T12:00:00Z", "t", "t").unwrap();
        let make_cb = |revoked_last: bool| {
            let items: Vec<Json> = tuples
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    cb_item(
                        (&format!("cb-{i}"), "PRAC", revoked_last && i + 1 == count),
                        ("2026-12-08T12:00:00Z", "2026-12-10T12:00:00Z"),
                        (t, &"1".repeat(64), &"2".repeat(64)),
                    )
                })
                .collect();
            mk_callbacks(items)
        };
        assert!(check_callbacks_fresh(&doc, batch_ord, &make_cb(false), as_of_secs).unwrap());
        assert!(!check_callbacks_fresh(&doc, batch_ord, &make_cb(true), as_of_secs).unwrap());
    }
}
