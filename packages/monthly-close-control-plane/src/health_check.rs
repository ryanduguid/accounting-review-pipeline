// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Deterministic read-only Xero CSV health check.
//! Emits risk-ranked findings (High, Medium, Low) with opaque references only
//! and deliberately no composite numeric score.

use crate::{
    Result, audit_log,
    decimal::Decimal,
    isodate::{self, Date},
    pycsv,
    pyjson::Json,
};
use num_bigint::BigInt;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    High,
    Medium,
    Low,
}

impl Risk {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::High => "High",
            Self::Medium => "Medium",
            Self::Low => "Low",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HealthFinding {
    pub finding_code: &'static str,
    pub risk: Risk,
    pub opaque_ref: String,
    pub where_to_fix: String,
    pub evidence_summary: String,
}

impl HealthFinding {
    pub fn to_json(&self) -> Json {
        Json::object([
            ("finding_code", Json::str(self.finding_code)),
            ("risk", Json::str(self.risk.as_str())),
            ("opaque_ref", Json::str(&self.opaque_ref)),
            ("where_to_fix", Json::str(&self.where_to_fix)),
            ("evidence_summary", Json::str(&self.evidence_summary)),
        ])
    }
}

#[derive(Clone, Debug)]
pub struct HealthCheckConfig<'a> {
    pub contacts: Option<&'a Path>,
    pub transactions: Option<&'a Path>,
    pub trial_balance: Option<&'a Path>,
    pub account_classes: Option<&'a Path>,
    pub bank_summary: Option<&'a Path>,
    pub as_of: Option<Date>,
    pub period_start: Option<Date>,
    pub period_end: Option<Date>,
    pub stale_days: i32,
    pub duplicate_window_days: i32,
    pub concentration_pct: i128,
    pub hash_key: Option<&'a [u8]>,
}

impl Default for HealthCheckConfig<'_> {
    fn default() -> Self {
        Self {
            contacts: None,
            transactions: None,
            trial_balance: None,
            account_classes: None,
            bank_summary: None,
            as_of: None,
            period_start: None,
            period_end: None,
            stale_days: 30,
            duplicate_window_days: 7,
            concentration_pct: 30,
            hash_key: None,
        }
    }
}

pub struct CsvTable {
    index: BTreeMap<String, usize>,
    rows: Vec<(usize, Vec<String>)>,
}

pub(crate) const XERO_TB_V1_MARKERS: [&str; 6] = [
    "ReportDate",
    "Tenant",
    "Section",
    "AccountID",
    "YTDDebit",
    "YTDCredit",
];

fn match_csv_headers(
    headers: &[String],
    index: &BTreeMap<String, usize>,
    legacy: &[&str],
    exact_alt: &[&str],
    alt_markers: &[&str],
    label: &str,
) -> Result<bool> {
    if !exact_alt.is_empty()
        && headers.len() == exact_alt.len()
        && headers.iter().zip(exact_alt).all(|(h, req)| h == req)
    {
        return Ok(true);
    }
    if !alt_markers.is_empty() && headers.iter().any(|h| alt_markers.contains(&h.as_str())) {
        return Err(format!("{label}: canonical schema header mismatch"));
    }
    for &req in legacy {
        if !index.contains_key(req) {
            return Err(format!("{label}: missing required header '{req}'"));
        }
    }
    Ok(false)
}

impl CsvTable {
    pub fn load(path: &Path, required: &[&str], label: &str) -> Result<Self> {
        let (table, _) = Self::load_with_exact_alt(path, required, &[], &[], label)?;
        Ok(table)
    }

    pub(crate) fn load_with_exact_alt(
        path: &Path,
        legacy: &[&str],
        exact_alt: &[&str],
        alt_markers: &[&str],
        label: &str,
    ) -> Result<(Self, bool)> {
        let bytes = crate::beneath::read(path).map_err(|e| format!("cannot read {label}: {e}"))?;
        let raw = String::from_utf8(bytes).map_err(|e| format!("cannot read {label}: {e}"))?;
        let text = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
        let mut records = pycsv::Reader::strict(text);
        let header = records
            .next()
            .ok_or_else(|| format!("{label}: CSV file is empty"))?
            .map_err(|e| format!("{label}: CSV parse error: {e}"))?;
        let width = header.len();
        let mut headers = Vec::with_capacity(width);
        let mut index = BTreeMap::new();
        for (col, name) in header.iter().enumerate() {
            let trimmed = name.trim().to_string();
            if trimmed.is_empty() || index.insert(trimmed.clone(), col).is_some() {
                return Err(format!(
                    "{label}: ambiguous or blank header column '{trimmed}'"
                ));
            }
            headers.push(trimmed);
        }
        let is_alt = match_csv_headers(&headers, &index, legacy, exact_alt, alt_markers, label)?;
        let mut rows = Vec::new();
        for (idx, rec) in records.enumerate() {
            let row_num = idx + 2;
            let fields = rec.map_err(|e| format!("{label} row {row_num}: CSV parse error: {e}"))?;
            if fields.iter().all(|f| f.trim().is_empty()) {
                continue;
            }
            if fields.len() != width {
                return Err(format!(
                    "{label} row {row_num}: ragged row has {} columns, expected {width}",
                    fields.len()
                ));
            }
            rows.push((row_num, fields));
        }
        Ok((Self { index, rows }, is_alt))
    }

    pub fn rows(&self) -> &[(usize, Vec<String>)] {
        &self.rows
    }

    pub fn cell<'a>(&'a self, row: &'a [String], col: &str) -> &'a str {
        self.index
            .get(col)
            .and_then(|&i| row.get(i))
            .map_or("", |s| s.trim())
    }
}

fn valid_decimal_syntax(raw: &str) -> bool {
    let body = raw.strip_prefix('-').unwrap_or(raw);
    if body.is_empty() || body.contains('_') || body.contains('e') || body.contains('E') {
        return false;
    }
    let (int_part, frac_part) = match body.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (body, None),
    };
    if let Some(f) = frac_part
        && (f.is_empty() || f.len() > 2 || !f.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    if int_part.contains(',') {
        let mut parts = int_part.split(',');
        let first = parts.next().unwrap_or("");
        if !(1..=3).contains(&first.len()) || !first.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        parts.all(|p| p.len() == 3 && p.bytes().all(|b| b.is_ascii_digit()))
    } else {
        !int_part.is_empty() && int_part.bytes().all(|b| b.is_ascii_digit())
    }
}

/// Strict monetary parser: rejects blank, scientific notation, underscores and malformed commas.
pub fn parse_cents_strict(raw: &str, label: &str) -> Result<i128> {
    let trimmed = raw.trim();
    if !valid_decimal_syntax(trimmed) {
        return Err(format!("{label}: invalid decimal amount"));
    }
    let cleaned = trimmed.replace(',', "");
    let dec = Decimal::parse(&cleaned).map_err(|_| format!("{label}: invalid decimal amount"))?;
    dec.exact_cents()
        .ok_or_else(|| format!("{label}: amount must have at most 2 decimal places"))
}

/// Optional monetary parser used only for empty Debit/Credit cells in transaction exports.
pub fn parse_cents_optional(raw: &str, label: &str) -> Result<i128> {
    if raw.trim().is_empty() {
        return Ok(0);
    }
    parse_cents_strict(raw, label)
}

pub fn is_valid_abn(raw: &str) -> bool {
    const WEIGHTS: [u32; 11] = [10, 1, 3, 5, 7, 9, 11, 13, 15, 17, 19];
    let digits: Vec<u32> = raw
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_digit(10))
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default();
    if digits.len() != 11 || digits[0] == 0 {
        return false;
    }
    let mut sum = (digits[0] - 1) * WEIGHTS[0];
    for i in 1..11 {
        sum += digits[i] * WEIGHTS[i];
    }
    sum.is_multiple_of(89)
}

pub fn normalise_contact_name(raw: &str) -> String {
    let mut words: Vec<String> = raw
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    loop {
        let len = words.len();
        if len >= 2 && words[len - 2] == "pty" && words[len - 1] == "ltd" {
            words.truncate(len - 2);
            continue;
        }
        if matches!(
            words.last().map(String::as_str),
            Some("pty" | "ltd" | "limited" | "trust" | "inc" | "llp" | "llc")
        ) {
            words.pop();
            continue;
        }
        break;
    }
    words.join(" ")
}

fn emit_contact_group_findings(
    key: &[u8],
    by_abn: BTreeMap<String, Vec<usize>>,
    by_norm: BTreeMap<String, Vec<usize>>,
    findings: &mut Vec<HealthFinding>,
) {
    for (abn, rows) in by_abn {
        if rows.len() >= 2 {
            findings.push(HealthFinding {
                finding_code: "ABN_DUPLICATE",
                risk: Risk::Medium,
                opaque_ref: audit_log::hash_ref(key, "abn", &abn),
                where_to_fix: format!("Contacts export rows {rows:?}"),
                evidence_summary: format!(
                    "{} contact records share the same valid ABN checksum. Checksum check only; does not verify ABR registration or entity identity.",
                    rows.len()
                ),
            });
        }
    }
    for (norm, rows) in by_norm {
        if rows.len() >= 2 {
            findings.push(HealthFinding {
                finding_code: "CONTACT_DUPLICATE",
                risk: Risk::Medium,
                opaque_ref: audit_log::hash_ref(key, "cnt", &norm),
                where_to_fix: format!("Contacts export rows {rows:?}"),
                evidence_summary: format!(
                    "{} contact records normalise to the same name after stripping punctuation and legal suffixes.",
                    rows.len()
                ),
            });
        }
    }
}

/// An export with a header and no rows checks nothing, so it must not pass. The
/// ledger may hold none, so it is a finding to confirm and not a refusal.
fn require_rows(key: &[u8], empty: bool, label: &str, findings: &mut Vec<HealthFinding>) {
    if empty {
        findings.push(HealthFinding {
            finding_code: "MISSING_EVIDENCE",
            risk: Risk::Medium,
            opaque_ref: audit_log::hash_ref(key, "evd", label),
            where_to_fix: format!("Confirm that the ledger has none, or export the {label} again"),
            evidence_summary: format!(
                "The {label} has no data rows, so nothing in it was checked."
            ),
        });
    }
}

fn check_contacts(key: &[u8], path: &Path, findings: &mut Vec<HealthFinding>) -> Result<()> {
    let table = CsvTable::load(path, &["ContactName", "TaxNumber"], "contacts CSV")?;
    require_rows(key, table.rows().is_empty(), "contacts CSV", findings);
    let mut by_abn: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut by_norm: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (row_num, row) in table.rows() {
        let name = table.cell(row, "ContactName");
        let abn = table.cell(row, "TaxNumber");
        if !abn.is_empty() {
            let compact: String = abn.chars().filter(char::is_ascii_digit).collect();
            if !is_valid_abn(abn) {
                findings.push(HealthFinding {
                    finding_code: "ABN_INVALID",
                    risk: Risk::High,
                    opaque_ref: audit_log::hash_ref(key, "cnt", &format!("row:{row_num}:{name}")),
                    where_to_fix: format!("Contacts export row {row_num} (TaxNumber)"),
                    evidence_summary: "Contact tax number fails the ATO 11-digit mod-89 checksum. Checksum check only; does not verify ABR registration or entity identity.".into(),
                });
            } else {
                by_abn.entry(compact).or_default().push(*row_num);
            }
        }
        let norm = normalise_contact_name(name);
        if !norm.is_empty() {
            by_norm.entry(norm).or_default().push(*row_num);
        }
    }
    emit_contact_group_findings(key, by_abn, by_norm, findings);
    Ok(())
}

struct TxRow {
    row_num: usize,
    date: Date,
    account: String,
    contact_norm: String,
    reference: String,
    tax_type: String,
    amount_cents: i128,
}

fn checked_tx_amount(debit: i128, credit: i128, row_num: usize) -> Result<i128> {
    debit
        .checked_sub(credit)
        .ok_or_else(|| format!("account transactions CSV row {row_num}: debit - credit overflow"))
}

fn checked_tb_closing(opening: i128, debit: i128, credit: i128, row_num: usize) -> Result<i128> {
    opening
        .checked_add(debit)
        .and_then(|v| v.checked_sub(credit))
        .ok_or_else(|| format!("trial balance CSV row {row_num}: balance arithmetic overflow"))
}

fn load_transactions(path: &Path) -> Result<Vec<TxRow>> {
    const REQ: [&str; 8] = [
        "Date",
        "AccountCode",
        "Contact",
        "Description",
        "Reference",
        "TaxType",
        "Debit",
        "Credit",
    ];
    let table = CsvTable::load(path, &REQ, "account transactions CSV")?;
    let mut out = Vec::with_capacity(table.rows().len());
    for (row_num, row) in table.rows() {
        let date = isodate::date_fromisoformat(table.cell(row, "Date"))
            .ok_or_else(|| format!("account transactions CSV row {row_num}: invalid ISO date"))?;
        let debit = parse_cents_optional(table.cell(row, "Debit"), "transactions Debit")?;
        let credit = parse_cents_optional(table.cell(row, "Credit"), "transactions Credit")?;
        let amount_cents = checked_tx_amount(debit, credit, *row_num)?;
        out.push(TxRow {
            row_num: *row_num,
            date,
            account: table.cell(row, "AccountCode").to_string(),
            contact_norm: normalise_contact_name(table.cell(row, "Contact")),
            reference: table.cell(row, "Reference").to_string(),
            tax_type: table.cell(row, "TaxType").to_string(),
            amount_cents,
        });
    }
    Ok(out)
}

fn majority_code(counts: &BTreeMap<String, usize>) -> Option<&str> {
    let total: usize = counts.values().sum();
    if total < 2 {
        return None;
    }
    counts
        .iter()
        .max_by_key(|(_, c)| *c)
        .filter(|(_, c)| **c * 2 > total)
        .map(|(k, _)| k.as_str())
}

fn check_gst_codes(key: &[u8], txs: &[TxRow], findings: &mut Vec<HealthFinding>) {
    let mut by_contact: BTreeMap<&str, BTreeMap<String, usize>> = BTreeMap::new();
    let mut by_account: BTreeMap<&str, BTreeMap<String, usize>> = BTreeMap::new();
    for tx in txs {
        if !tx.tax_type.is_empty() {
            if !tx.contact_norm.is_empty() {
                *by_contact
                    .entry(&tx.contact_norm)
                    .or_default()
                    .entry(tx.tax_type.clone())
                    .or_default() += 1;
            }
            *by_account
                .entry(&tx.account)
                .or_default()
                .entry(tx.tax_type.clone())
                .or_default() += 1;
        }
    }
    for tx in txs {
        if tx.tax_type.is_empty() {
            findings.push(HealthFinding {
                finding_code: "GST_TAX_CODE_MISSING",
                risk: Risk::High,
                opaque_ref: audit_log::hash_ref(key, "txn", &format!("row:{}", tx.row_num)),
                where_to_fix: format!("Account transactions row {} (TaxType)", tx.row_num),
                evidence_summary: "Transaction line is missing a GST tax code.".into(),
            });
            continue;
        }
        let norm = by_contact
            .get(tx.contact_norm.as_str())
            .and_then(majority_code)
            .or_else(|| by_account.get(tx.account.as_str()).and_then(majority_code));
        if let Some(expected) = norm
            && tx.tax_type != expected
        {
            findings.push(HealthFinding {
                finding_code: "GST_TAX_CODE_INCONSISTENT",
                risk: Risk::Medium,
                opaque_ref: audit_log::hash_ref(key, "txn", &format!("row:{}", tx.row_num)),
                where_to_fix: format!("Account transactions row {} (TaxType)", tx.row_num),
                evidence_summary: format!(
                    "Line tax code '{}' differs from historical majority '{expected}'.",
                    tx.tax_type
                ),
            });
        }
    }
}

fn check_duplicate_expenses(
    key: &[u8],
    txs: &[TxRow],
    window_days: i32,
    findings: &mut Vec<HealthFinding>,
) {
    let mut seen_pairs: BTreeSet<(usize, usize)> = BTreeSet::new();
    for i in 0..txs.len() {
        let a = &txs[i];
        if a.contact_norm.is_empty() || a.amount_cents <= 0 {
            continue;
        }
        for b in &txs[i + 1..] {
            if a.contact_norm != b.contact_norm || a.amount_cents != b.amount_cents {
                continue;
            }
            let same_ref = !a.reference.is_empty() && a.reference == b.reference;
            let day_diff =
                (i64::from(isodate::ordinal(a.date)) - i64::from(isodate::ordinal(b.date))).abs();
            if (same_ref || day_diff <= i64::from(window_days))
                && seen_pairs.insert((a.row_num, b.row_num))
            {
                findings.push(HealthFinding {
                    finding_code: "POSSIBLE_DUPLICATE_EXPENSE",
                    risk: Risk::High,
                    opaque_ref: audit_log::hash_ref(
                        key,
                        "dup",
                        &format!("{}:{}:{}", a.row_num, b.row_num, a.contact_norm),
                    ),
                    where_to_fix: format!("Account transactions rows {} and {}", a.row_num, b.row_num),
                    evidence_summary: format!(
                        "Same contact and exact debit expense within {day_diff} day(s) (matching reference: {same_ref})."
                    ),
                });
            }
        }
    }
}

fn check_concentration(
    key: &[u8],
    txs: &[TxRow],
    threshold_pct: i128,
    findings: &mut Vec<HealthFinding>,
) -> Result<()> {
    let mut totals: BTreeMap<&str, i128> = BTreeMap::new();
    let mut grand: i128 = 0;
    for tx in txs {
        if tx.contact_norm.is_empty() {
            continue;
        }
        let abs = tx.amount_cents.checked_abs().ok_or_else(|| {
            format!(
                "account transactions CSV row {}: amount overflow",
                tx.row_num
            )
        })?;
        let entry = totals.entry(&tx.contact_norm).or_default();
        *entry = entry
            .checked_add(abs)
            .ok_or("account transactions contact total overflow")?;
        grand = grand
            .checked_add(abs)
            .ok_or("account transactions grand total overflow")?;
    }
    if grand == 0 || totals.len() < 2 {
        return Ok(());
    }
    let grand_big = BigInt::from(grand);
    let thresh_big = &grand_big * threshold_pct;
    for (contact, vol) in totals {
        let vol_100 = BigInt::from(vol) * 100;
        if vol_100 >= thresh_big {
            let pct = vol_100 / &grand_big;
            findings.push(HealthFinding {
                finding_code: "CONCENTRATION_RISK",
                risk: Risk::Medium,
                opaque_ref: audit_log::hash_ref(key, "cnt", contact),
                where_to_fix: "Account transactions contact concentration review".into(),
                evidence_summary: format!("Single contact accounts for {pct}% of transaction volume (threshold {threshold_pct}%)."),
            });
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AccountClass {
    Asset,
    Liability,
    Equity,
    Revenue,
    Expense,
    ContraAsset,
    ContraLiability,
    ContraEquity,
    ContraRevenue,
    ContraExpense,
    EitherSign,
    Suspense,
    Clearing,
}

impl AccountClass {
    fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "asset" => Some(Self::Asset),
            "liability" => Some(Self::Liability),
            "equity" => Some(Self::Equity),
            "revenue" => Some(Self::Revenue),
            "expense" => Some(Self::Expense),
            "contra_asset" => Some(Self::ContraAsset),
            "contra_liability" => Some(Self::ContraLiability),
            "contra_equity" => Some(Self::ContraEquity),
            "contra_revenue" => Some(Self::ContraRevenue),
            "contra_expense" => Some(Self::ContraExpense),
            "either_sign" => Some(Self::EitherSign),
            "suspense" => Some(Self::Suspense),
            "clearing" => Some(Self::Clearing),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Asset => "asset",
            Self::Liability => "liability",
            Self::Equity => "equity",
            Self::Revenue => "revenue",
            Self::Expense => "expense",
            Self::ContraAsset => "contra_asset",
            Self::ContraLiability => "contra_liability",
            Self::ContraEquity => "contra_equity",
            Self::ContraRevenue => "contra_revenue",
            Self::ContraExpense => "contra_expense",
            Self::EitherSign => "either_sign",
            Self::Suspense => "suspense",
            Self::Clearing => "clearing",
        }
    }
}

fn load_account_classes(path: &Path) -> Result<BTreeMap<String, AccountClass>> {
    let table = CsvTable::load(
        path,
        &["AccountCode", "AccountClass"],
        "account classes CSV",
    )?;
    let mut map = BTreeMap::new();
    for (row_num, row) in table.rows() {
        let code = table.cell(row, "AccountCode");
        if code.is_empty() {
            return Err(format!(
                "account classes CSV row {row_num}: blank AccountCode"
            ));
        }
        let class = AccountClass::parse(table.cell(row, "AccountClass"))
            .ok_or_else(|| format!("account classes CSV row {row_num}: unknown AccountClass"))?;
        if map.insert(code.to_string(), class).is_some() {
            return Err(format!(
                "account classes CSV row {row_num}: duplicate AccountCode"
            ));
        }
    }
    Ok(map)
}

fn period_drift_risk(days: i64) -> (Risk, &'static str) {
    if days <= 7 {
        (Risk::Low, "1-7 days")
    } else if days <= 30 {
        (Risk::Medium, "8-30 days")
    } else {
        (Risk::High, "31+ days")
    }
}

fn check_out_of_period_postings(
    key: &[u8],
    txs: &[TxRow],
    period_start: Option<Date>,
    period_end: Date,
    findings: &mut Vec<HealthFinding>,
) {
    let end_ord = i64::from(isodate::ordinal(period_end));
    let start_ord = period_start.map(|d| i64::from(isodate::ordinal(d)));
    for tx in txs {
        let tx_ord = i64::from(isodate::ordinal(tx.date));
        if tx_ord > end_ord {
            let days = tx_ord - end_ord;
            let (risk, bucket) = period_drift_risk(days);
            findings.push(HealthFinding {
                finding_code: "OUT_OF_PERIOD_POSTING",
                risk,
                opaque_ref: audit_log::hash_ref(key, "oop", &format!("row:{}", tx.row_num)),
                where_to_fix: format!("Account transactions row {} (Date)", tx.row_num),
                evidence_summary: format!(
                    "Transaction date falls {days} day(s) after period end ({bucket})."
                ),
            });
        } else if let Some(s_ord) = start_ord
            && tx_ord < s_ord
        {
            let days = s_ord - tx_ord;
            let (risk, bucket) = period_drift_risk(days);
            findings.push(HealthFinding {
                finding_code: "OUT_OF_PERIOD_POSTING",
                risk,
                opaque_ref: audit_log::hash_ref(key, "oop", &format!("row:{}", tx.row_num)),
                where_to_fix: format!("Account transactions row {} (Date)", tx.row_num),
                evidence_summary: format!(
                    "Transaction date falls {days} day(s) before period start ({bucket})."
                ),
            });
        }
    }
}

fn tb_finding(
    key: &[u8],
    finding_code: &'static str,
    risk: Risk,
    row_num: usize,
    code: &str,
    evidence_summary: String,
) -> HealthFinding {
    HealthFinding {
        finding_code,
        risk,
        opaque_ref: audit_log::hash_ref(key, "acc", code),
        where_to_fix: format!("Trial balance row {row_num}"),
        evidence_summary,
    }
}

fn check_tb_account_class(
    key: &[u8],
    row_num: usize,
    code: &str,
    closing: i128,
    class: AccountClass,
    findings: &mut Vec<HealthFinding>,
) {
    let normal_debit = matches!(
        class,
        AccountClass::Asset
            | AccountClass::Expense
            | AccountClass::ContraLiability
            | AccountClass::ContraEquity
            | AccountClass::ContraRevenue
    );
    let normal_credit = matches!(
        class,
        AccountClass::Liability
            | AccountClass::Equity
            | AccountClass::Revenue
            | AccountClass::ContraAsset
            | AccountClass::ContraExpense
    );
    if matches!(class, AccountClass::Suspense | AccountClass::Clearing) && closing != 0 {
        findings.push(tb_finding(
            key,
            "NON_ZERO_SUSPENSE_CLEARING",
            Risk::High,
            row_num,
            code,
            "Suspense or clearing account carries a non-zero closing balance at period end.".into(),
        ));
    } else if normal_debit && closing < 0 {
        findings.push(tb_finding(
            key,
            "INVERSE_NORMAL_BALANCE",
            Risk::Medium,
            row_num,
            code,
            format!(
                "Closing balance has opposite sign to normal debit class '{}'.",
                class.as_str()
            ),
        ));
    } else if normal_credit && closing > 0 {
        findings.push(tb_finding(
            key,
            "INVERSE_NORMAL_BALANCE",
            Risk::Medium,
            row_num,
            code,
            format!(
                "Closing balance has opposite sign to normal credit class '{}'.",
                class.as_str()
            ),
        ));
    }
}

fn parse_tb_row<'a>(
    table: &'a CsvTable,
    row_num: usize,
    row: &'a [String],
    seen: &mut BTreeSet<&'a str>,
) -> Result<(&'a str, i128, i128, i128, i128)> {
    let code = table.cell(row, "AccountCode");
    if code.is_empty() {
        return Err(format!(
            "trial balance CSV row {row_num}: blank AccountCode"
        ));
    }
    if !seen.insert(code) {
        return Err(format!(
            "trial balance CSV row {row_num}: duplicate AccountCode"
        ));
    }
    let opening = parse_cents_strict(table.cell(row, "OpeningBalance"), "TB OpeningBalance")?;
    let debit = parse_cents_strict(table.cell(row, "Debit"), "TB Debit")?;
    let credit = parse_cents_strict(table.cell(row, "Credit"), "TB Credit")?;
    let closing = parse_cents_strict(table.cell(row, "ClosingBalance"), "TB ClosingBalance")?;
    if checked_tb_closing(opening, debit, credit, row_num)? != closing {
        return Err(format!(
            "trial balance CSV row {row_num}: Opening + Debit - Credit does not equal ClosingBalance"
        ));
    }
    Ok((code, opening, debit, credit, closing))
}

pub(crate) struct XeroTbRow<'a> {
    pub row_num: usize,
    pub code: &'a str,
    pub opening: i128,
    pub debit: i128,
    pub credit: i128,
    pub closing: i128,
}

fn parse_non_neg_cents(raw: &str, label: &str) -> Result<i128> {
    if raw.trim_start().starts_with('-') {
        return Err(format!("{label}: amount must be non-negative"));
    }
    parse_cents_strict(raw, label)
}

fn checked_xero_tb_balances(
    debit: i128,
    credit: i128,
    ytd_debit: i128,
    ytd_credit: i128,
    row_num: usize,
) -> Result<(i128, i128)> {
    let closing = ytd_debit
        .checked_sub(ytd_credit)
        .ok_or_else(|| format!("trial balance CSV row {row_num}: closing balance overflow"))?;
    let movement = debit
        .checked_sub(credit)
        .ok_or_else(|| format!("trial balance CSV row {row_num}: movement overflow"))?;
    let opening = closing
        .checked_sub(movement)
        .ok_or_else(|| format!("trial balance CSV row {row_num}: opening balance overflow"))?;
    Ok((opening, closing))
}

fn checked_xero_tb_sum(acc: i128, val: i128, label: &str) -> Result<i128> {
    acc.checked_add(val)
        .ok_or_else(|| format!("trial balance CSV: {label} total overflow"))
}

fn require_xero_tb_field<'a>(
    table: &'a CsvTable,
    row_num: usize,
    row: &'a [String],
    col: &str,
) -> Result<&'a str> {
    let val = table.cell(row, col);
    if val.is_empty() {
        return Err(format!("trial balance CSV row {row_num}: blank {col}"));
    }
    Ok(val)
}

struct XeroTbValidation<'a> {
    seen_ids: BTreeSet<&'a str>,
    seen_codes: BTreeSet<&'a str>,
    meta: Option<(&'a str, &'a str)>,
    sum_dr: i128,
    sum_cr: i128,
    sum_ytd_dr: i128,
    sum_ytd_cr: i128,
}

impl<'a> XeroTbValidation<'a> {
    fn check_meta(&mut self, report_date: &'a str, tenant: &'a str, row_num: usize) -> Result<()> {
        if let Some((first_date, first_tenant)) = self.meta {
            if report_date != first_date {
                return Err(format!(
                    "trial balance CSV row {row_num}: multiple ReportDate values"
                ));
            }
            if tenant != first_tenant {
                return Err(format!(
                    "trial balance CSV row {row_num}: multiple Tenant values"
                ));
            }
        } else {
            self.meta = Some((report_date, tenant));
        }
        Ok(())
    }
}

fn parse_xero_tb_v1_row<'a>(
    table: &'a CsvTable,
    row_num: usize,
    row: &'a [String],
    state: &mut XeroTbValidation<'a>,
) -> Result<XeroTbRow<'a>> {
    let report_date = table.cell(row, "ReportDate");
    if isodate::date_fromisoformat(report_date).is_none() {
        return Err(format!(
            "trial balance CSV row {row_num}: invalid ReportDate"
        ));
    }
    let tenant = require_xero_tb_field(table, row_num, row, "Tenant")?;
    let _ = require_xero_tb_field(table, row_num, row, "Section")?;
    let account_id = require_xero_tb_field(table, row_num, row, "AccountID")?;
    let _ = require_xero_tb_field(table, row_num, row, "AccountName")?;
    let code = require_xero_tb_field(table, row_num, row, "AccountCode")?;
    state.check_meta(report_date, tenant, row_num)?;
    if !state.seen_ids.insert(account_id) {
        return Err(format!(
            "trial balance CSV row {row_num}: duplicate AccountID"
        ));
    }
    if !state.seen_codes.insert(code) {
        return Err(format!(
            "trial balance CSV row {row_num}: duplicate AccountCode"
        ));
    }
    let debit = parse_non_neg_cents(table.cell(row, "Debit"), "TB Debit")?;
    let credit = parse_non_neg_cents(table.cell(row, "Credit"), "TB Credit")?;
    let ytd_debit = parse_non_neg_cents(table.cell(row, "YTDDebit"), "TB YTDDebit")?;
    let ytd_credit = parse_non_neg_cents(table.cell(row, "YTDCredit"), "TB YTDCredit")?;
    let (opening, closing) =
        checked_xero_tb_balances(debit, credit, ytd_debit, ytd_credit, row_num)?;
    state.sum_dr = checked_xero_tb_sum(state.sum_dr, debit, "Debit")?;
    state.sum_cr = checked_xero_tb_sum(state.sum_cr, credit, "Credit")?;
    state.sum_ytd_dr = checked_xero_tb_sum(state.sum_ytd_dr, ytd_debit, "YTDDebit")?;
    state.sum_ytd_cr = checked_xero_tb_sum(state.sum_ytd_cr, ytd_credit, "YTDCredit")?;
    Ok(XeroTbRow {
        row_num,
        code,
        opening,
        debit,
        credit,
        closing,
    })
}

fn require_tb_rows(table: &CsvTable) -> Result<()> {
    if table.rows().is_empty() {
        return Err("trial balance CSV contains no data rows".into());
    }
    Ok(())
}

pub(crate) fn load_xero_tb_v1_rows<'a>(table: &'a CsvTable) -> Result<Vec<XeroTbRow<'a>>> {
    require_tb_rows(table)?;
    let mut state = XeroTbValidation {
        seen_ids: BTreeSet::new(),
        seen_codes: BTreeSet::new(),
        meta: None,
        sum_dr: 0,
        sum_cr: 0,
        sum_ytd_dr: 0,
        sum_ytd_cr: 0,
    };
    let mut out = Vec::with_capacity(table.rows().len());
    for (row_num, row) in table.rows() {
        out.push(parse_xero_tb_v1_row(table, *row_num, row, &mut state)?);
    }
    if state.sum_dr != state.sum_cr {
        return Err("trial balance CSV: movement Debit and Credit totals do not balance".into());
    }
    if state.sum_ytd_dr != state.sum_ytd_cr {
        return Err("trial balance CSV: YTD Debit and Credit totals do not balance".into());
    }
    Ok(out)
}

fn load_legacy_tb_rows<'a>(table: &'a CsvTable) -> Result<Vec<XeroTbRow<'a>>> {
    require_tb_rows(table)?;
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut out = Vec::with_capacity(table.rows().len());
    for (row_num, row) in table.rows() {
        let (code, opening, debit, credit, closing) =
            parse_tb_row(table, *row_num, row, &mut seen)?;
        out.push(XeroTbRow {
            row_num: *row_num,
            code,
            opening,
            debit,
            credit,
            closing,
        });
    }
    Ok(out)
}

fn check_trial_balance(
    key: &[u8],
    path: &Path,
    classes: Option<&BTreeMap<String, AccountClass>>,
    findings: &mut Vec<HealthFinding>,
) -> Result<()> {
    let legacy = [
        "AccountCode",
        "AccountName",
        "OpeningBalance",
        "Debit",
        "Credit",
        "ClosingBalance",
    ];
    let (table, is_v1) = CsvTable::load_with_exact_alt(
        path,
        &legacy,
        &crate::loader::TB_COLUMNS,
        &XERO_TB_V1_MARKERS,
        "trial balance CSV",
    )?;
    let rows = if is_v1 {
        load_xero_tb_v1_rows(&table)?
    } else {
        load_legacy_tb_rows(&table)?
    };
    let mut unmapped: usize = 0;
    for r in rows {
        if r.opening != 0 && r.debit == 0 && r.credit == 0 {
            findings.push(tb_finding(
                key,
                "DORMANT_ACCOUNT_BALANCE",
                Risk::Low,
                r.row_num,
                r.code,
                "Account carries a non-zero opening balance with zero period movement.".into(),
            ));
        }
        if let Some(class_map) = classes {
            match class_map.get(r.code).copied() {
                Some(c) => check_tb_account_class(key, r.row_num, r.code, r.closing, c, findings),
                None => unmapped += 1,
            }
        }
    }
    if classes.is_some() && unmapped > 0 {
        findings.push(HealthFinding {
            finding_code: "UNMAPPED_ACCOUNT_COVERAGE",
            risk: Risk::Low,
            opaque_ref: audit_log::hash_ref(key, "cov", "account_classes"),
            where_to_fix: "Account classes CSV mapping".into(),
            evidence_summary: format!("{unmapped} of {} trial balance accounts are not mapped in account classes and were not sign-checked.", table.rows().len()),
        });
    }
    Ok(())
}

fn check_bank_summary(
    key: &[u8],
    path: &Path,
    as_of: Date,
    stale_days: i32,
    findings: &mut Vec<HealthFinding>,
) -> Result<()> {
    const REQ: [&str; 6] = [
        "BankAccount",
        "Date",
        "Description",
        "Reference",
        "Amount",
        "Reconciled",
    ];
    let table = CsvTable::load(path, &REQ, "bank summary CSV")?;
    require_rows(key, table.rows().is_empty(), "bank summary CSV", findings);
    let as_of_ord = i64::from(isodate::ordinal(as_of));
    let stale_limit = i64::from(stale_days);
    for (row_num, row) in table.rows() {
        let tx_date = isodate::date_fromisoformat(table.cell(row, "Date"))
            .ok_or_else(|| format!("bank summary CSV row {row_num}: invalid ISO date"))?;
        let _amount = parse_cents_strict(table.cell(row, "Amount"), "bank summary Amount")?;
        let rec = table.cell(row, "Reconciled").to_ascii_lowercase();
        if matches!(rec.as_str(), "yes" | "true" | "reconciled") {
            continue;
        }
        let age = as_of_ord - i64::from(isodate::ordinal(tx_date));
        if age > stale_limit {
            let risk = if age >= stale_limit.saturating_mul(2) {
                Risk::High
            } else {
                Risk::Medium
            };
            findings.push(HealthFinding {
                finding_code: "STALE_UNRECONCILED_BANK",
                risk,
                opaque_ref: audit_log::hash_ref(key, "bnk", &format!("row:{row_num}")),
                where_to_fix: format!("Bank summary row {row_num}"),
                evidence_summary: format!(
                    "Unreconciled bank item is {age} days old (threshold {stale_days} days)."
                ),
            });
        }
    }
    Ok(())
}

fn summarise_findings(mut findings: Vec<HealthFinding>) -> Json {
    findings.sort_by(|a, b| {
        a.risk
            .cmp(&b.risk)
            .then_with(|| a.finding_code.cmp(b.finding_code))
            .then_with(|| a.opaque_ref.cmp(&b.opaque_ref))
    });
    let high = findings.iter().filter(|f| f.risk == Risk::High).count() as i64;
    let med = findings.iter().filter(|f| f.risk == Risk::Medium).count() as i64;
    let low = findings.iter().filter(|f| f.risk == Risk::Low).count() as i64;
    let status = if findings.is_empty() {
        "PASS"
    } else {
        "REVIEW"
    };
    Json::object([
        ("status", Json::str(status)),
        (
            "summary",
            Json::object([
                ("high", Json::int(high)),
                ("medium", Json::int(med)),
                ("low", Json::int(low)),
                ("total", Json::int(findings.len() as i64)),
            ]),
        ),
        (
            "findings",
            Json::Array(findings.iter().map(HealthFinding::to_json).collect()),
        ),
    ])
}

fn validate_config(config: &HealthCheckConfig<'_>) -> Result<()> {
    if config.stale_days < 0
        || config.duplicate_window_days < 0
        || !(1..=100).contains(&config.concentration_pct)
    {
        return Err("health-check thresholds out of range (stale-days >= 0, duplicate-window-days >= 0, concentration-pct in 1..=100)".into());
    }
    if config.contacts.is_none()
        && config.transactions.is_none()
        && config.trial_balance.is_none()
        && config.bank_summary.is_none()
    {
        return Err("health-check requires at least 1 input (--contacts, --transactions, --trial-balance or --bank-summary)".into());
    }
    if config.account_classes.is_some() && config.trial_balance.is_none() {
        return Err("--account-classes requires --trial-balance".into());
    }
    if let Some(start) = config.period_start {
        let end = config
            .period_end
            .ok_or("--period-start requires --period-end YYYY-MM-DD")?;
        if start > end {
            return Err("--period-start must be on or before --period-end".into());
        }
    }
    Ok(())
}

pub fn run(config: &HealthCheckConfig<'_>) -> Result<Json> {
    validate_config(config)?;
    let classes = config
        .account_classes
        .map(load_account_classes)
        .transpose()?;
    let owned_key;
    let key: &[u8] = match config.hash_key {
        Some(k) => k,
        None => {
            owned_key = audit_log::ephemeral_hash_key()?;
            &owned_key
        }
    };
    let mut findings = Vec::new();
    if let Some(p) = config.contacts {
        check_contacts(key, p, &mut findings)?;
    }
    let mut inferred_as_of = config.as_of;
    if let Some(p) = config.transactions {
        let txs = load_transactions(p)?;
        if inferred_as_of.is_none() {
            inferred_as_of = txs.iter().map(|t| t.date).max();
        }
        require_rows(key, txs.is_empty(), "transactions CSV", &mut findings);
        check_gst_codes(key, &txs, &mut findings);
        check_duplicate_expenses(key, &txs, config.duplicate_window_days, &mut findings);
        check_concentration(key, &txs, config.concentration_pct, &mut findings)?;
        if let Some(period_end) = config.period_end {
            check_out_of_period_postings(key, &txs, config.period_start, period_end, &mut findings);
        }
    } else if config.period_end.is_some() {
        findings.push(HealthFinding {
            finding_code: "MISSING_EVIDENCE",
            risk: Risk::Medium,
            opaque_ref: audit_log::hash_ref(key, "evd", "transactions"),
            where_to_fix: "Provide --transactions CSV export for out-of-period posting review"
                .into(),
            evidence_summary: "Period end was supplied without an account transactions export; out-of-period postings could not be checked.".into(),
        });
    }
    if let Some(p) = config.trial_balance {
        check_trial_balance(key, p, classes.as_ref(), &mut findings)?;
    }
    if let Some(p) = config.bank_summary {
        let as_of = inferred_as_of.ok_or("bank summary stale check requires --as-of YYYY-MM-DD when no transactions are supplied")?;
        check_bank_summary(key, p, as_of, config.stale_days, &mut findings)?;
    }
    Ok(summarise_findings(findings))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pyjson;
    use crate::test_support::TempDir;
    use std::fs;

    fn synth_abn(a: &str, b: &str, c: &str, d: &str) -> String {
        format!("{a} {b} {c} {d}")
    }

    #[test]
    fn abn_checksum_contact_normalisation_and_strict_cents() {
        assert!(is_valid_abn(&synth_abn("51", "824", "753", "556")));
        assert!(!is_valid_abn(&synth_abn("51", "824", "753", "557")));
        assert!(!is_valid_abn(&synth_abn("01", "824", "753", "556")));
        assert_eq!(
            normalise_contact_name("Harbour-Side Trading Pty. Ltd."),
            "harbour side trading"
        );
        assert_eq!(normalise_contact_name("Bayside Trust"), "bayside");
        assert_eq!(parse_cents_strict("1,234.50", "x").unwrap(), 123_450);
        assert_eq!(parse_cents_optional("", "x").unwrap(), 0);
        for bad in ["", "1e2", "1_000", ",,,", "1,2,3", "1.234", "1234,567"] {
            assert!(parse_cents_strict(bad, "x").is_err(), "should reject {bad}");
        }
    }

    fn write_sample_exports(
        dir: &TempDir,
    ) -> (
        std::path::PathBuf,
        std::path::PathBuf,
        std::path::PathBuf,
        std::path::PathBuf,
    ) {
        let abn1 = synth_abn("51", "824", "753", "556");
        let abn2 = synth_abn("53", "004", "085", "616");
        let bad_abn = synth_abn("12", "345", "678", "901");
        let contacts = dir.join("contacts.csv");
        fs::write(&contacts, format!("ContactName,TaxNumber\nHarbour Plumbing Pty Ltd,{abn1}\nHarbour Plumbing Ltd,{abn1}\nBad Tax Co,{bad_abn}\nUnique Co,{abn2}\nNo Abn Co,\n---,\n")).unwrap();
        let txs = dir.join("transactions.csv");
        fs::write(&txs, "Date,AccountCode,Contact,Description,Reference,TaxType,Debit,Credit\n2026-10-01,400,Harbour Plumbing Pty Ltd,Pipe repair,INV-1,GST on Expenses,100.00,\n2026-10-02,400,Harbour Plumbing Pty Ltd,Pipe repair,INV-1,GST on Expenses,100.00,0.00\n2026-10-20,400,Harbour Plumbing Pty Ltd,Later pipe,INV-9,GST on Expenses,100.00,0.00\n2026-10-05,400,Harbour Plumbing Pty Ltd,Parts,INV-2,GST Free Expenses,50.00,0.00\n2026-10-06,400,Bayside Electric,Wire,INV-3,,20.00,0.00\n2026-10-06,200,Customer Co,Credit note,CN-1,GST on Income,0.00,80.00\n2026-10-07,200,Customer Co,Credit note,CN-1,GST on Income,0.00,80.00\n").unwrap();
        let tb = dir.join("tb.csv");
        fs::write(&tb, "AccountCode,AccountName,OpeningBalance,Debit,Credit,ClosingBalance\n190,Old Deposit,500.00,0.00,0.00,500.00\n200,Sales,0.00,0.00,270.00,-270.00\n").unwrap();
        let bank = dir.join("bank.csv");
        fs::write(&bank, "BankAccount,Date,Description,Reference,Amount,Reconciled\nOperating,2026-08-01,Cheque 1,CHQ1,-50.00,No\nOperating,2026-09-01,Cheque 2,CHQ2,-25.00,No\nOperating,2026-10-18,Recent,CHQ3,-10.00,No\nOperating,2026-10-05,Deposit,DEP1,100.00,Yes\n").unwrap();
        (contacts, txs, tb, bank)
    }

    #[test]
    fn health_check_emits_risk_ranked_opaque_findings_without_raw_pii() {
        let dir = TempDir::new();
        let (contacts, txs, tb, bank) = write_sample_exports(&dir);
        let report = run(&HealthCheckConfig {
            contacts: Some(&contacts),
            transactions: Some(&txs),
            trial_balance: Some(&tb),
            bank_summary: Some(&bank),
            ..Default::default()
        })
        .unwrap();
        let dumped = pyjson::dumps(&report, false);
        assert!(report.at("status").is_str("REVIEW"));
        let abn1 = synth_abn("51", "824", "753", "556");
        for forbidden in ["score", "Harbour Plumbing", abn1.as_str(), "Pipe repair"] {
            assert!(!dumped.contains(forbidden), "leaked {forbidden}");
        }
        for code in [
            "ABN_INVALID",
            "ABN_DUPLICATE",
            "CONTACT_DUPLICATE",
            "GST_TAX_CODE_MISSING",
            "GST_TAX_CODE_INCONSISTENT",
            "POSSIBLE_DUPLICATE_EXPENSE",
            "CONCENTRATION_RISK",
            "DORMANT_ACCOUNT_BALANCE",
            "STALE_UNRECONCILED_BANK",
        ] {
            assert!(dumped.contains(code), "missing {code}");
        }
    }

    #[test]
    fn health_check_fails_closed_on_ragged_csv_and_bounds() {
        assert!(run(&HealthCheckConfig::default()).is_err());
        assert!(
            run(&HealthCheckConfig {
                concentration_pct: 0,
                ..Default::default()
            })
            .is_err()
        );
        let dir = TempDir::new();
        for (name, body) in [
            ("ragged.csv", "ContactName,TaxNumber\nOnlyOneCell\n"),
            ("bad_hdr.csv", "Wrong,TaxNumber\nA,1\n"),
            ("dup.csv", "ContactName,ContactName\nA,B\n"),
            ("empty.csv", ""),
            ("bad_q.csv", "ContactName,TaxNumber\n\"unterminated,1\n"),
            ("bad_qh.csv", "\"unterminated\n"),
        ] {
            let f = dir.join(name);
            fs::write(&f, body).unwrap();
            assert!(
                run(&HealthCheckConfig {
                    contacts: Some(&f),
                    ..Default::default()
                })
                .is_err(),
                "{name}"
            );
        }
        let bad_tb = dir.join("bad_tb.csv");
        fs::write(&bad_tb, "AccountCode,AccountName,OpeningBalance,Debit,Credit,ClosingBalance\n100,Bank,100.00,50.00,0.00,999.00\n").unwrap();
        assert!(
            run(&HealthCheckConfig {
                trial_balance: Some(&bad_tb),
                ..Default::default()
            })
            .is_err()
        );
    }

    #[test]
    fn health_check_handles_bank_edge_cases() {
        let dir = TempDir::new();
        let as_of = isodate::date_fromisoformat("2026-10-10");
        let bank = dir.join("bank.csv");
        fs::write(&bank, "BankAccount,Date,Description,Reference,Amount,Reconciled\nOp,2026-10-01,Item,R1,10.00,Yes\n").unwrap();
        assert!(
            run(&HealthCheckConfig {
                bank_summary: Some(&bank),
                ..Default::default()
            })
            .is_err()
        );
        let pass = run(&HealthCheckConfig {
            bank_summary: Some(&bank),
            as_of,
            ..Default::default()
        })
        .unwrap();
        assert!(pass.at("status").is_str("PASS"));
        let bnk_bad = dir.join("bnk_bad.csv");
        fs::write(
            &bnk_bad,
            "BankAccount,Date,Description,Reference,Amount,Reconciled\nOp,bad,D,R,1.00,No\n",
        )
        .unwrap();
        assert!(
            run(&HealthCheckConfig {
                bank_summary: Some(&bnk_bad),
                as_of,
                ..Default::default()
            })
            .is_err()
        );
    }

    #[test]
    fn health_check_handles_gst_fallback_and_single_tx() {
        let dir = TempDir::new();
        let as_of = isodate::date_fromisoformat("2026-10-10");
        let tx_bad = dir.join("tx_bad.csv");
        fs::write(&tx_bad, "Date,AccountCode,Contact,Description,Reference,TaxType,Debit,Credit\nbad,400,A,D,R,GST,1.00,0\n").unwrap();
        assert!(
            run(&HealthCheckConfig {
                transactions: Some(&tx_bad),
                ..Default::default()
            })
            .is_err()
        );
        let tx_edge = dir.join("tx_edge.csv");
        fs::write(&tx_edge, "Date,AccountCode,Contact,Description,Reference,TaxType,Debit,Credit\n2026-10-01,400,,Blank,R1,GST,0.00,0.00\n2026-10-02,400,Solo Co,I1,R2,GST,10.00,0.00\n2026-10-03,400,Solo Co,I2,R3,GST,20.00,0.00\n2026-10-04,400,One Off,I3,R4,FREE,30.00,0.00\n\n").unwrap();
        let res = run(&HealthCheckConfig {
            transactions: Some(&tx_edge),
            as_of,
            ..Default::default()
        })
        .unwrap();
        assert!(pyjson::dumps(&res, false).contains("GST_TAX_CODE_INCONSISTENT"));
        let single = dir.join("single.csv");
        fs::write(&single, "Date,AccountCode,Contact,Description,Reference,TaxType,Debit,Credit\n2026-10-01,400,Solo,D,R,GST,10.00,0.00\n").unwrap();
        let pass = run(&HealthCheckConfig {
            transactions: Some(&single),
            as_of,
            ..Default::default()
        })
        .unwrap();
        assert!(pass.at("status").is_str("PASS"));
    }

    #[test]
    fn contact_names_keep_letters_outside_ascii() {
        assert_eq!(
            normalise_contact_name("\u{674e}\u{4f1f}"),
            "\u{674e}\u{4f1f}"
        );
        assert_eq!(
            normalise_contact_name("CAF\u{c9} Noir Pty Ltd"),
            "caf\u{e9} noir"
        );
        assert_ne!(
            normalise_contact_name("Zo\u{eb} Trading"),
            normalise_contact_name("Zo\u{e9} Trading")
        );
        let dir = TempDir::new();
        let txs = dir.join("transactions.csv");
        fs::write(
            &txs,
            "Date,AccountCode,Contact,Description,Reference,TaxType,Debit,Credit\n\
             2026-10-01,400,\u{674e}\u{4f1f},Fabricated,INV-1,GST on Expenses,100.00,\n\
             2026-10-02,400,\u{674e}\u{4f1f},Fabricated,INV-1,GST on Expenses,100.00,\n",
        )
        .unwrap();
        let result = run(&HealthCheckConfig {
            transactions: Some(&txs),
            ..HealthCheckConfig::default()
        })
        .unwrap();
        assert!(result.at("status").is_str("REVIEW"));
        assert!(pyjson::dumps(&result, false).contains("POSSIBLE_DUPLICATE_EXPENSE"));
    }

    #[test]
    fn an_export_with_no_rows_does_not_pass() {
        let dir = TempDir::new();
        let file = |name: &str, header: &str| {
            let path = dir.join(name);
            fs::write(&path, format!("{header}\n")).unwrap();
            path
        };
        let contacts = file("contacts.csv", "ContactName,TaxNumber");
        let transactions = file(
            "transactions.csv",
            "Date,AccountCode,Contact,Description,Reference,TaxType,Debit,Credit",
        );
        let trial_balance = file(
            "tb.csv",
            "AccountCode,AccountName,OpeningBalance,Debit,Credit,ClosingBalance",
        );
        let bank_summary = file(
            "bank.csv",
            "BankAccount,Date,Description,Reference,Amount,Reconciled",
        );
        let result = run(&HealthCheckConfig {
            contacts: Some(&contacts),
            transactions: Some(&transactions),
            bank_summary: Some(&bank_summary),
            as_of: isodate::date_fromisoformat("2026-10-31"),
            ..HealthCheckConfig::default()
        })
        .unwrap();
        assert!(result.at("status").is_str("REVIEW"));
        let findings = result.at("findings").as_array().unwrap();
        assert_eq!(findings.len(), 3);
        assert!(
            findings
                .iter()
                .all(|finding| finding.at("finding_code").is_str("MISSING_EVIDENCE"))
        );
        assert_eq!(
            run(&HealthCheckConfig {
                trial_balance: Some(&trial_balance),
                ..HealthCheckConfig::default()
            })
            .unwrap_err(),
            "trial balance CSV contains no data rows"
        );
    }

    #[test]
    fn health_check_keyed_hash_ref_differs_across_keys() {
        let dir = TempDir::new();
        let abn = synth_abn("51", "824", "753", "556");
        let contacts = dir.join("c.csv");
        fs::write(
            &contacts,
            format!("ContactName,TaxNumber\nAlpha Pty Ltd,{abn}\nAlpha Ltd,{abn}\n"),
        )
        .unwrap();
        let k1 = b"health-check-key-one-32-bytes-ok";
        let k2 = b"health-check-key-two-32-bytes-ok";
        let r1 = run(&HealthCheckConfig {
            contacts: Some(&contacts),
            hash_key: Some(k1),
            ..Default::default()
        })
        .unwrap();
        let r1_again = run(&HealthCheckConfig {
            contacts: Some(&contacts),
            hash_key: Some(k1),
            ..Default::default()
        })
        .unwrap();
        let r2 = run(&HealthCheckConfig {
            contacts: Some(&contacts),
            hash_key: Some(k2),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(pyjson::dumps(&r1, false), pyjson::dumps(&r1_again, false));
        assert_ne!(pyjson::dumps(&r1, false), pyjson::dumps(&r2, false));
    }

    #[test]
    fn health_check_fails_closed_on_i128_overflow() {
        assert!(checked_tx_amount(i128::MAX, -1, 2).is_err());
        assert!(checked_tb_closing(i128::MAX, 1, 0, 2).is_err());
        assert!(checked_tb_closing(i128::MIN, 0, 1, 2).is_err());
        let mk_tx = |row_num, contact: &str, amount_cents| TxRow {
            row_num,
            date: isodate::date_fromisoformat("2026-10-01").unwrap(),
            account: "400".into(),
            contact_norm: contact.into(),
            reference: String::new(),
            tax_type: "GST".into(),
            amount_cents,
        };
        let key = b"health-check-overflow-test-32byt";
        let mut findings = Vec::new();
        assert!(check_concentration(key, &[mk_tx(2, "a", i128::MIN)], 30, &mut findings).is_err());
        assert!(
            check_concentration(
                key,
                &[mk_tx(2, "a", i128::MAX), mk_tx(3, "a", 1)],
                30,
                &mut findings
            )
            .is_err()
        );
        assert!(
            check_concentration(
                key,
                &[mk_tx(2, "a", i128::MAX), mk_tx(3, "b", 1)],
                30,
                &mut findings
            )
            .is_err()
        );
    }

    #[test]
    fn health_check_account_classes_inverse_suspense_and_unmapped_coverage() {
        const TB: &str = "AccountCode,AccountName,OpeningBalance,Debit,Credit,ClosingBalance\n\
            100,Cash,0.00,100.00,0.00,100.00\nSECRET_ACC,Secret Receivable,0.00,0.00,50.00,-50.00\n\
            105,Accum Depn,0.00,25.00,0.00,25.00\n200,Creditors,0.00,40.00,0.00,40.00\n\
            205,Contra Liab,0.00,0.00,10.00,-10.00\n300,Share Capital,0.00,10.00,0.00,10.00\n\
            305,Drawings Contra,0.00,0.00,15.00,-15.00\n400,Sales,0.00,20.00,0.00,20.00\n\
            405,Sales Discounts,0.00,0.00,5.00,-5.00\n500,Rent,0.00,0.00,30.00,-30.00\n\
            505,Purchase Rebates,0.00,12.00,0.00,12.00\n600,Bank Overdraft,0.00,0.00,500.00,-500.00\n\
            800,Suspense,0.00,10.00,0.00,10.00\n801,Clearing Zero,0.00,0.00,0.00,0.00\n\
            802,Clearing Open,0.00,0.00,25.00,-25.00\n999,Unmapped Account,0.00,1.00,0.00,1.00\n";
        const CLS: &str = "AccountCode,AccountClass\n100,asset\nSECRET_ACC,asset\n105,contra_asset\n\
            200,liability\n205,contra_liability\n300,equity\n305,contra_equity\n400,revenue\n\
            405,contra_revenue\n500,expense\n505,contra_expense\n600,either_sign\n\
            800,suspense\n801,clearing\n802,clearing\n";
        let dir = TempDir::new();
        let (tb, classes) = (dir.join("tb.csv"), dir.join("classes.csv"));
        fs::write(&tb, TB).unwrap();
        fs::write(&classes, CLS).unwrap();
        let report = run(&HealthCheckConfig {
            trial_balance: Some(&tb),
            account_classes: Some(&classes),
            ..Default::default()
        })
        .unwrap();
        let dumped = pyjson::dumps(&report, false);
        assert!(report.at("status").is_str("REVIEW"));
        assert!(
            !dumped.contains("Secret Receivable")
                && !dumped.contains("SECRET_ACC")
                && !dumped.contains("score")
        );
        let findings = report.at("findings").as_array().unwrap();
        let count_code = |c: &str| {
            findings
                .iter()
                .filter(|f| f.at("finding_code").is_str(c))
                .count()
        };
        assert_eq!(count_code("INVERSE_NORMAL_BALANCE"), 10);
        assert_eq!(count_code("NON_ZERO_SUSPENSE_CLEARING"), 2);
        assert_eq!(count_code("UNMAPPED_ACCOUNT_COVERAGE"), 1);
        assert_eq!(AccountClass::EitherSign.as_str(), "either_sign");
        assert_eq!(AccountClass::Suspense.as_str(), "suspense");
        assert_eq!(AccountClass::Clearing.as_str(), "clearing");
    }

    #[test]
    fn health_check_account_classes_fail_closed_validation() {
        let dir = TempDir::new();
        let (tb, contacts, ok_classes) = (
            dir.join("tb.csv"),
            dir.join("contacts.csv"),
            dir.join("ok.csv"),
        );
        fs::write(&tb, "AccountCode,AccountName,OpeningBalance,Debit,Credit,ClosingBalance\n100,Cash,0.00,10.00,0.00,10.00\n").unwrap();
        fs::write(&contacts, "ContactName,TaxNumber\nAlpha Pty Ltd,\n").unwrap();
        fs::write(&ok_classes, "AccountCode,AccountClass\n100,asset\n").unwrap();
        let err = run(&HealthCheckConfig {
            contacts: Some(&contacts),
            account_classes: Some(&ok_classes),
            ..Default::default()
        })
        .unwrap_err();
        assert!(err.contains("--account-classes requires --trial-balance"));
        for (name, body, leak) in [
            ("blank.csv", "AccountCode,AccountClass\n,asset\n", "asset"),
            (
                "unknown.csv",
                "AccountCode,AccountClass\n100,SENSITIVE_NAME\n",
                "SENSITIVE_NAME",
            ),
            (
                "dup.csv",
                "AccountCode,AccountClass\nSECRET_CODE,asset\nSECRET_CODE,expense\n",
                "SECRET_CODE",
            ),
        ] {
            let f = dir.join(name);
            fs::write(&f, body).unwrap();
            let e = run(&HealthCheckConfig {
                trial_balance: Some(&tb),
                account_classes: Some(&f),
                ..Default::default()
            })
            .unwrap_err();
            assert!(!e.contains(leak), "{name} leaked {leak}: {e}");
        }
    }

    #[test]
    fn health_check_trial_balance_rejects_blank_and_duplicate_codes_without_leaking() {
        let dir = TempDir::new();
        for (name, body) in [
            (
                "tb_blank.csv",
                "AccountCode,AccountName,OpeningBalance,Debit,Credit,ClosingBalance\n,Cash,0.00,10.00,0.00,10.00\n",
            ),
            (
                "tb_dup.csv",
                "AccountCode,AccountName,OpeningBalance,Debit,Credit,ClosingBalance\nSECRET_ACC,Cash,0.00,10.00,0.00,10.00\nSECRET_ACC,Cash2,0.00,10.00,0.00,10.00\n",
            ),
        ] {
            let f = dir.join(name);
            fs::write(&f, body).unwrap();
            let e = run(&HealthCheckConfig {
                trial_balance: Some(&f),
                ..Default::default()
            })
            .unwrap_err();
            assert!(!e.contains("SECRET_ACC"), "{name} leaked code: {e}");
        }
    }

    #[test]
    fn health_check_out_of_period_boundaries_and_endpoints() {
        const TXS: &str = "Date,AccountCode,Contact,Description,Reference,TaxType,Debit,Credit\n\
            2026-08-31,400,Alpha,Pre31,R1,GST,10.00,0.00\n2026-09-01,400,Alpha,Pre30,R2,GST,11.00,0.00\n\
            2026-09-23,400,Alpha,Pre8,R3,GST,12.00,0.00\n2026-09-24,400,Alpha,Pre7,R4,GST,13.00,0.00\n\
            2026-09-30,400,Alpha,Pre1,R5,GST,14.00,0.00\n2026-10-01,400,Alpha,StartDay,R6,GST,15.00,0.00\n\
            2026-10-31,400,Alpha,EndDay,R7,GST,16.00,0.00\n2026-11-01,400,Alpha,Post1,R8,GST,17.00,0.00\n\
            2026-11-07,400,Alpha,Post7,R9,GST,18.00,0.00\n2026-11-08,400,Alpha,Post8,R10,GST,19.00,0.00\n\
            2026-11-30,400,Alpha,Post30,R11,GST,20.00,0.00\n2026-12-01,400,Alpha,Post31,R12,GST,21.00,0.00\n";
        let dir = TempDir::new();
        let txs = dir.join("txs.csv");
        fs::write(&txs, TXS).unwrap();
        let report = run(&HealthCheckConfig {
            transactions: Some(&txs),
            period_start: isodate::date_fromisoformat("2026-10-01"),
            period_end: isodate::date_fromisoformat("2026-10-31"),
            ..Default::default()
        })
        .unwrap();
        let by_row: BTreeMap<String, String> = report
            .at("findings")
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f.at("finding_code").is_str("OUT_OF_PERIOD_POSTING"))
            .map(|f| {
                (
                    f.at("where_to_fix").as_pystr().unwrap().to_utf8().unwrap(),
                    f.at("risk").as_pystr().unwrap().to_utf8().unwrap(),
                )
            })
            .collect();
        assert_eq!(by_row.len(), 10);
        for (row, risk) in [
            (2, "High"),
            (3, "Medium"),
            (4, "Medium"),
            (5, "Low"),
            (6, "Low"),
            (9, "Low"),
            (10, "Low"),
            (11, "Medium"),
            (12, "Medium"),
            (13, "High"),
        ] {
            let key = format!("Account transactions row {row} (Date)");
            assert_eq!(
                by_row.get(&key).map(String::as_str),
                Some(risk),
                "row {row}"
            );
        }
    }

    #[test]
    fn health_check_period_missing_evidence_and_invalid_bounds() {
        let dir = TempDir::new();
        let (txs, tb) = (dir.join("txs.csv"), dir.join("tb.csv"));
        fs::write(&txs, "Date,AccountCode,Contact,Description,Reference,TaxType,Debit,Credit\n2026-10-15,400,Alpha,Ok,R1,GST,10.00,0.00\n").unwrap();
        fs::write(&tb, "AccountCode,AccountName,OpeningBalance,Debit,Credit,ClosingBalance\n100,Cash,0.00,10.00,0.00,10.00\n").unwrap();
        let (p_start, p_end) = (
            isodate::date_fromisoformat("2026-10-01"),
            isodate::date_fromisoformat("2026-10-31"),
        );
        let missing = run(&HealthCheckConfig {
            trial_balance: Some(&tb),
            period_end: p_end,
            ..Default::default()
        })
        .unwrap();
        assert!(pyjson::dumps(&missing, false).contains("MISSING_EVIDENCE"));
        for (s, e) in [(p_start, None), (p_end, p_start)] {
            assert!(
                run(&HealthCheckConfig {
                    transactions: Some(&txs),
                    period_start: s,
                    period_end: e,
                    ..Default::default()
                })
                .is_err()
            );
        }
    }

    #[test]
    fn health_check_accepts_xero_tb_v1_contract_fixtures_and_dormant_rows() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../contracts/xero-trial-balance-v1/fixtures");
        let dir = TempDir::new();
        let classes = dir.join("classes.csv");
        fs::write(
            &classes,
            "AccountCode,AccountClass\n090,asset\n800,liability\n",
        )
        .unwrap();
        let out = run(&HealthCheckConfig {
            trial_balance: Some(&fixtures.join("passing.csv")),
            account_classes: Some(&classes),
            ..Default::default()
        })
        .unwrap();
        assert!(out.at("status").is_str("PASS"), "{out:?}");

        for bad_fixture in ["failing_movement.csv", "failing_ytd.csv"] {
            assert!(
                run(&HealthCheckConfig {
                    trial_balance: Some(&fixtures.join(bad_fixture)),
                    ..Default::default()
                })
                .is_err(),
                "{bad_fixture}"
            );
        }
        assert!(checked_xero_tb_balances(0, 0, i128::MAX, -1, 2).is_err());
        assert!(checked_xero_tb_balances(i128::MAX, -1, 0, 0, 2).is_err());
        assert!(checked_xero_tb_balances(-1, i128::MAX, i128::MAX, 0, 2).is_err());
        assert!(checked_xero_tb_sum(i128::MAX, 1, "Debit").is_err());

        let dormant = dir.join("dormant.csv");
        fs::write(
            &dormant,
            "ReportDate,Tenant,Section,AccountID,AccountName,AccountCode,Debit,Credit,YTDDebit,YTDCredit\n\
             2026-06-30,Demo Co,Assets,id-1,Old Bond,190,0.00,0.00,500.00,0.00\n\
             2026-06-30,Demo Co,Equity,id-2,Retained Earnings,960,0.00,0.00,0.00,500.00\n",
        )
        .unwrap();
        let d_out = run(&HealthCheckConfig {
            trial_balance: Some(&dormant),
            ..Default::default()
        })
        .unwrap();
        assert!(pyjson::dumps(&d_out, false).contains("DORMANT_ACCOUNT_BALANCE"));
    }

    #[test]
    fn health_check_rejects_malformed_xero_tb_v1_headers_and_rows() {
        let dir = TempDir::new();
        let hdr = "ReportDate,Tenant,Section,AccountID,AccountName,AccountCode,Debit,Credit,YTDDebit,YTDCredit\n";
        for bad in [
            hdr.to_string(),
            "Tenant,ReportDate,Section,AccountID,AccountName,AccountCode,Debit,Credit,YTDDebit,YTDCredit\nDemo,2026-06-30,Assets,id-1,Bank,090,0,0,0,0\n".into(),
            "ReportDate,Tenant,Section,AccountID,AccountName,AccountCode,Debit,Credit,YTDDebit,YTDCredit,SessionID\n2026-06-30,Demo,Assets,id-1,Bank,090,0,0,0,0,s1\n".into(),
            "ReportDate,Tenant,Section,AccountID,AccountName,AccountCode,Debit,Credit,YTDDebit\n2026-06-30,Demo,Assets,id-1,Bank,090,0,0,0\n".into(),
            format!("{hdr}bad,Demo,Assets,id-1,Bank,090,0,0,0,0\n"),
            format!("{hdr}2026-06-30,,Assets,id-1,Bank,090,0,0,0,0\n"),
            format!("{hdr}2026-06-30,Demo,,id-1,Bank,090,0,0,0,0\n"),
            format!("{hdr}2026-06-30,Demo,Assets,,Bank,090,0,0,0,0\n"),
            format!("{hdr}2026-06-30,Demo,Assets,id-1,,090,0,0,0,0\n"),
            format!("{hdr}2026-06-30,Demo,Assets,id-1,Bank,,0,0,0,0\n"),
            format!("{hdr}2026-06-30,Demo,Assets,id-1,Bank,090,0,0,10,0\n2026-07-31,Demo,Liabilities,id-2,AP,800,0,0,0,10\n"),
            format!("{hdr}2026-06-30,Demo,Assets,id-1,Bank,090,0,0,10,0\n2026-06-30,Other,Liabilities,id-2,AP,800,0,0,0,10\n"),
            format!("{hdr}2026-06-30,Demo,Assets,id-1,Bank,090,0,0,10,0\n2026-06-30,Demo,Liabilities,id-1,AP,800,0,0,0,10\n"),
            format!("{hdr}2026-06-30,Demo,Assets,id-1,Bank,090,0,0,10,0\n2026-06-30,Demo,Liabilities,id-2,AP,090,0,0,0,10\n"),
            format!("{hdr}2026-06-30,Demo,Assets,id-1,Bank,090,-0.00,0,0,0\n"),
            format!("{hdr}2026-06-30,Demo,Assets,id-1,Bank,090,0,-1,0,0\n"),
            format!("{hdr}2026-06-30,Demo,Assets,id-1,Bank,090,0,0,-10,0\n"),
            format!("{hdr}2026-06-30,Demo,Assets,id-1,Bank,090,0,0,0,-10\n"),
        ] {
            let p = dir.join("bad_v1.csv");
            fs::write(&p, &bad).unwrap();
            assert!(
                run(&HealthCheckConfig {
                    trial_balance: Some(&p),
                    ..Default::default()
                })
                .is_err(),
                "{bad}"
            );
        }
    }
}
