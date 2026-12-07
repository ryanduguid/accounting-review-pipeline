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
    fs,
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
    pub bank_summary: Option<&'a Path>,
    pub as_of: Option<Date>,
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
            bank_summary: None,
            as_of: None,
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

impl CsvTable {
    pub fn load(path: &Path, required: &[&str], label: &str) -> Result<Self> {
        let raw = fs::read_to_string(path).map_err(|e| format!("cannot read {label}: {e}"))?;
        let text = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
        let mut records = pycsv::Reader::strict(text);
        let header = records
            .next()
            .ok_or_else(|| format!("{label}: CSV file is empty"))?
            .map_err(|e| format!("{label}: CSV parse error: {e}"))?;
        let width = header.len();
        let mut index = BTreeMap::new();
        for (col, name) in header.iter().enumerate() {
            let trimmed = name.trim().to_string();
            if trimmed.is_empty() || index.insert(trimmed.clone(), col).is_some() {
                return Err(format!(
                    "{label}: ambiguous or blank header column '{trimmed}'"
                ));
            }
        }
        for &req in required {
            if !index.contains_key(req) {
                return Err(format!("{label}: missing required header '{req}'"));
            }
        }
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
        Ok(Self { index, rows })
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
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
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

fn check_contacts(key: &[u8], path: &Path, findings: &mut Vec<HealthFinding>) -> Result<()> {
    let table = CsvTable::load(path, &["ContactName", "TaxNumber"], "contacts CSV")?;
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
        let amount_cents = debit.checked_sub(credit).ok_or_else(|| {
            format!("account transactions CSV row {row_num}: debit - credit overflow")
        })?;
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

fn check_trial_balance(key: &[u8], path: &Path, findings: &mut Vec<HealthFinding>) -> Result<()> {
    const REQ: [&str; 6] = [
        "AccountCode",
        "AccountName",
        "OpeningBalance",
        "Debit",
        "Credit",
        "ClosingBalance",
    ];
    let table = CsvTable::load(path, &REQ, "trial balance CSV")?;
    for (row_num, row) in table.rows() {
        let code = table.cell(row, "AccountCode");
        let opening = parse_cents_strict(table.cell(row, "OpeningBalance"), "TB OpeningBalance")?;
        let debit = parse_cents_strict(table.cell(row, "Debit"), "TB Debit")?;
        let credit = parse_cents_strict(table.cell(row, "Credit"), "TB Credit")?;
        let closing = parse_cents_strict(table.cell(row, "ClosingBalance"), "TB ClosingBalance")?;
        let expected = opening
            .checked_add(debit)
            .and_then(|v| v.checked_sub(credit))
            .ok_or_else(|| {
                format!(
                    "trial balance CSV row {row_num} (account {code}): balance arithmetic overflow"
                )
            })?;
        if expected != closing {
            return Err(format!(
                "trial balance CSV row {row_num} (account {code}): Opening + Debit - Credit does not equal ClosingBalance"
            ));
        }
        if opening != 0 && debit == 0 && credit == 0 {
            findings.push(HealthFinding {
                finding_code: "DORMANT_ACCOUNT_BALANCE",
                risk: Risk::Low,
                opaque_ref: audit_log::hash_ref(key, "acc", code),
                where_to_fix: format!("Trial balance row {row_num} (account code {code})"),
                evidence_summary:
                    "Account carries a non-zero opening balance with zero period movement.".into(),
            });
        }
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

pub fn run(config: &HealthCheckConfig<'_>) -> Result<Json> {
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
        check_gst_codes(key, &txs, &mut findings);
        check_duplicate_expenses(key, &txs, config.duplicate_window_days, &mut findings);
        check_concentration(key, &txs, config.concentration_pct, &mut findings)?;
    }
    if let Some(p) = config.trial_balance {
        check_trial_balance(key, p, &mut findings)?;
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
        let dir = TempDir::new();
        let max_d = format!("{}.{:02}", i128::MAX / 100, i128::MAX % 100);
        let tx_sub = dir.join("tx_sub.csv");
        fs::write(&tx_sub, format!("Date,AccountCode,Contact,Description,Reference,TaxType,Debit,Credit\n2026-10-01,400,A,D,R,GST,{max_d},-1.00\n")).unwrap();
        assert!(
            run(&HealthCheckConfig {
                transactions: Some(&tx_sub),
                ..Default::default()
            })
            .is_err()
        );
        let tb_ovf = dir.join("tb_ovf.csv");
        fs::write(&tb_ovf, format!("AccountCode,AccountName,OpeningBalance,Debit,Credit,ClosingBalance\n100,Bank,{max_d},1.00,0.00,0.00\n")).unwrap();
        assert!(
            run(&HealthCheckConfig {
                trial_balance: Some(&tb_ovf),
                ..Default::default()
            })
            .is_err()
        );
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
}
