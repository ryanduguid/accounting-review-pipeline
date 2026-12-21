// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Validate one immutable byte snapshot, then retain the digest of those bytes.
use crate::{
    Result,
    decimal::Decimal,
    isodate::{self, Date},
    models::*,
    pycsv::DictReader,
    pyjson::{self, Json, LoadError},
    pypath, pytext, redact,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

pub const TB_COLUMNS: [&str; 10] = [
    "ReportDate",
    "Tenant",
    "Section",
    "AccountID",
    "AccountName",
    "AccountCode",
    "Debit",
    "Credit",
    "YTDDebit",
    "YTDCredit",
];
pub const OPEN_COLUMNS: [&str; 7] = [
    "ItemID",
    "Severity",
    "Owner",
    "DueDate",
    "Status",
    "Description",
    "Resolution",
];
pub const ACTIVITY_COLUMNS: [&str; 2] = ["Label", "Amount"];
pub const GST_COLUMNS: [&str; 6] = [
    "Date",
    "AccountID",
    "AccountName",
    "Debit",
    "Credit",
    "Description",
];
pub const BANK_COLUMNS: [&str; 3] = ["AccountID", "StatementBalance", "GLBalance"];
pub const TIE_COLUMNS: [&str; 5] = [
    "StatementLine",
    "StatementAmount",
    "WorkpaperRef",
    "SourceFile",
    "Status",
];
pub const MAPPING_COLUMNS: [&str; 3] = ["StatementLine", "AccountID", "NormalBalance"];
pub const PRIOR_COLUMNS: [&str; 3] = ["FindingCode", "Slot", "Status"];
pub const ASSERTIONS: [&str; 5] = [
    "pack_complete",
    "tie_outs_done",
    "open_items_listed",
    "variances_explained",
    "self_reviewed",
];

#[derive(Clone, Debug)]
pub struct SourceSnapshot {
    pub path: PathBuf,
    pub content: Vec<u8>,
    pub sha256: String,
}

fn safe_path(path: &Path) -> String {
    redact::path_text(&pypath::text(path))
}

impl SourceSnapshot {
    pub fn new(path: &Path, content: Vec<u8>) -> Self {
        let sha256 = crate::sha256(&content);
        Self {
            path: path.to_owned(),
            content,
            sha256,
        }
    }
    pub fn capture(path: &Path, label: &str) -> Result<Self> {
        let content = fs::read(path).map_err(|e| {
            let path = safe_path(path);
            if e.kind() == std::io::ErrorKind::NotFound {
                format!("{label} does not exist: {path}.")
            } else {
                format!(
                    "{label} could not be read: {path} ({}).",
                    redact::credentials(&e.to_string())
                )
            }
        })?;
        Ok(Self::new(path, content))
    }
    pub fn text(&self, label: &str, bom: bool) -> Result<&str> {
        let text = std::str::from_utf8(&self.content).map_err(|_| {
            format!(
                "{label} could not be read as UTF-8: {}.",
                safe_path(&self.path)
            )
        })?;
        Ok(if bom {
            text.strip_prefix('\u{feff}').unwrap_or(text)
        } else {
            text
        })
    }
}

pub fn parse_iso_date(value: &str, field: &str, path: &Path, row: Option<usize>) -> Result<Date> {
    if let Some(date) = isodate::date_fromisoformat(value) {
        return Ok(date);
    }
    let where_ = row.map_or(String::new(), |n| format!("row {n} "));
    Err(format!(
        "{}:{where_}{field} must be an ISO date.",
        safe_path(path)
    ))
}

fn accounting_number(raw: &str) -> bool {
    let raw = raw.strip_prefix(['-', '+']).unwrap_or(raw);
    let raw = raw.strip_prefix('$').unwrap_or(raw);
    let mut parts = raw.split('.');
    let integer = parts.next().unwrap_or("");
    let digits =
        |s: &str| !s.is_empty() && s.chars().all(|c| pytext::decimal_value(c as u32).is_some());
    if let Some(frac) = parts.next()
        && !digits(frac)
    {
        return false;
    }
    if parts.next().is_some() {
        return false;
    }
    let groups: Vec<_> = integer.split(',').collect();
    if groups.len() == 1 {
        return digits(integer);
    }
    (1..=3).contains(&groups[0].chars().count())
        && digits(groups[0])
        && groups[1..]
            .iter()
            .all(|s| s.chars().count() == 3 && digits(s))
}

pub fn parse_money(value: Option<&str>, field: &str, row: usize, path: &Path) -> Result<Decimal> {
    let raw = pytext::strip(value.unwrap_or(""));
    let invalid = || {
        format!(
            "{}: row {row} has invalid {field}: {}.",
            safe_path(path),
            redact::credentials(&pytext::repr(raw))
        )
    };
    if !accounting_number(raw) {
        return Err(invalid());
    }
    Decimal::parse(&raw.replace(['$', ','], "")).map_err(|_| invalid())
}

struct CsvRow {
    number: usize,
    values: BTreeMap<String, Option<String>>,
    path: PathBuf,
}

impl CsvRow {
    fn text(&self, field: &str, empty: bool) -> Result<String> {
        let text = pytext::strip(self.values[field].as_deref().unwrap_or(""));
        let path = safe_path(&self.path);
        if text.is_empty() && !empty {
            return Err(format!("{path}: row {} has an empty {field}.", self.number));
        }
        if pytext::control_or_format(text, false) {
            return Err(format!(
                "{path}: row {} {field} contains a control or formatting character.",
                self.number
            ));
        }
        if redact::joins(field) {
            if text.contains(redact::MARKER) {
                return Err(format!(
                    "{path}: row {} {field} holds a redaction marker; marker numbers restart in each run, so it cannot be matched.",
                    self.number
                ));
            }
            if redact::identifier(text) {
                return Ok(text.to_owned());
            }
        }
        Ok(redact::credentials(text))
    }
    fn money(&self, field: &str) -> Result<Decimal> {
        parse_money(
            self.values[field].as_deref(),
            field,
            self.number,
            &self.path,
        )
    }
    fn date(&self, field: &str) -> Result<Date> {
        parse_iso_date(
            &self.text(field, false)?,
            field,
            &self.path,
            Some(self.number),
        )
    }
}

fn csv_rows(snapshot: &SourceSnapshot, required: &[&str], label: &str) -> Result<Vec<CsvRow>> {
    csv_rows_optional(snapshot, required, &[], label)
}

#[expect(clippy::too_many_lines, reason = "reads and validates one CSV's rows")]
fn csv_rows_optional(
    snapshot: &SourceSnapshot,
    required: &[&str],
    optional: &[&str],
    label: &str,
) -> Result<Vec<CsvRow>> {
    let path = safe_path(&snapshot.path);
    let csv_error =
        || format!("{path}: {label} is not valid CSV: field larger than field limit (131072).");
    let mut reader = DictReader::new(snapshot.text(label, true)?).map_err(|_| csv_error())?;
    let headers = reader
        .fieldnames
        .as_ref()
        .ok_or_else(|| format!("{path}: CSV has no header row."))?;
    let duplicates: BTreeSet<_> = headers
        .iter()
        .filter(|name| headers.iter().filter(|other| other == name).count() > 1)
        .cloned()
        .collect();
    if !duplicates.is_empty() {
        return Err(format!(
            "{path}: duplicate column heading(s): {}.",
            redact::credentials(&duplicates.into_iter().collect::<Vec<_>>().join(", "))
        ));
    }
    let expected: BTreeSet<_> = required.iter().copied().collect();
    let allowed: BTreeSet<_> = required.iter().chain(optional).copied().collect();
    let actual: BTreeSet<_> = headers.iter().map(String::as_str).collect();
    let missing: Vec<_> = expected.difference(&actual).copied().collect();
    let unexpected: Vec<_> = actual.difference(&allowed).copied().collect();
    let mut detail = Vec::new();
    if !missing.is_empty() {
        detail.push(format!("missing {}", missing.join(", ")));
    }
    if !unexpected.is_empty() {
        detail.push(format!("unexpected {}", unexpected.join(", ")));
    }
    if !detail.is_empty() {
        return Err(format!(
            "{path}: canonical schema mismatch ({}).",
            redact::credentials(&detail.join("; "))
        ));
    }
    let headers = headers.clone();
    let mut rows = Vec::new();
    while let Some(row) = reader.next() {
        let row = row.map_err(|_| csv_error())?;
        let number = reader.line_num();
        if row.has_extra {
            return Err(format!(
                "{path}: row {number} has more fields than its header."
            ));
        }
        rows.push(CsvRow {
            number,
            values: headers.iter().cloned().zip(row.values).collect(),
            path: snapshot.path.clone(),
        });
    }
    Ok(rows)
}

pub fn load_canonical_tb(snapshot: &SourceSnapshot) -> Result<Vec<TrialBalanceRow>> {
    let path = safe_path(&snapshot.path);
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    for r in csv_rows(snapshot, &TB_COLUMNS, "Trial-balance file")? {
        let row = TrialBalanceRow {
            report_date: r.date("ReportDate")?,
            tenant: r.text("Tenant", false)?,
            section: r.text("Section", false)?,
            account_id: r.text("AccountID", false)?,
            account_name: r.text("AccountName", false)?,
            account_code: r.text("AccountCode", true)?,
            debit: r.money("Debit")?,
            credit: r.money("Credit")?,
            ytd_debit: r.money("YTDDebit")?,
            ytd_credit: r.money("YTDCredit")?,
        };
        if !seen.insert((row.tenant.clone(), row.account_id.clone())) {
            return Err(format!(
                "{path}: duplicate control key Tenant={}, AccountID={}.",
                pytext::repr(&row.tenant),
                pytext::repr(&row.account_id)
            ));
        }
        rows.push(row);
    }
    if rows.is_empty() {
        return Err(format!("{path}: no trial-balance rows were supplied."));
    }
    if rows.iter().any(|r| r.tenant != rows[0].tenant) {
        return Err(format!(
            "{path}: a canonical trial balance must contain exactly one tenant."
        ));
    }
    if rows.iter().any(|r| r.report_date != rows[0].report_date) {
        return Err(format!(
            "{path}: a canonical trial balance must contain exactly one ReportDate."
        ));
    }
    Ok(rows)
}

pub fn load_open_items(snapshot: &SourceSnapshot) -> Result<Vec<OpenItem>> {
    let path = safe_path(&snapshot.path);
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    for r in csv_rows(snapshot, &OPEN_COLUMNS, "Open-items file")? {
        let item_id = r.text("ItemID", false)?;
        if !seen.insert(item_id.clone()) {
            return Err(format!(
                "{path}: duplicate ItemID {}.",
                pytext::repr(&item_id)
            ));
        }
        let severity = r.text("Severity", false)?;
        if !["BLOCKING", "EXPLAIN", "TRIVIAL"].contains(&severity.as_str()) {
            return Err(format!(
                "{path}: row {} Severity must be BLOCKING, EXPLAIN, or TRIVIAL.",
                r.number
            ));
        }
        let status = r.text("Status", false)?;
        if !["OPEN", "CLEARED"].contains(&status.as_str()) {
            return Err(format!(
                "{path}: row {} Status must be OPEN or CLEARED.",
                r.number
            ));
        }
        let due_date = r.date("DueDate")?;
        rows.push(OpenItem {
            item_id,
            severity,
            due_date,
            status,
            owner: r.text("Owner", false)?,
            description: r.text("Description", false)?,
            resolution: r.text("Resolution", true)?,
        });
    }
    Ok(rows)
}

pub fn load_activity_statement(snapshot: &SourceSnapshot) -> Result<Vec<ActivityLabel>> {
    let path = safe_path(&snapshot.path);
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    for r in csv_rows(snapshot, &ACTIVITY_COLUMNS, "Activity-statement file")? {
        let label = r.text("Label", false)?;
        if !seen.insert(label.clone()) {
            return Err(format!("{path}: duplicate Label {}.", pytext::repr(&label)));
        }
        rows.push(ActivityLabel {
            label,
            amount: r.money("Amount")?,
        });
    }
    if rows.is_empty() {
        return Err(format!("{path}: no activity-statement rows were supplied."));
    }
    Ok(rows)
}

pub fn load_gst_control(snapshot: &SourceSnapshot) -> Result<Vec<GstControlRow>> {
    load_control(snapshot, "GST-control")
}

/// The PAYG withholding control file, in the GST control file's columns.
pub fn load_paygw_control(snapshot: &SourceSnapshot) -> Result<Vec<GstControlRow>> {
    load_control(snapshot, "PAYG withholding control")
}

fn load_control(snapshot: &SourceSnapshot, noun: &str) -> Result<Vec<GstControlRow>> {
    let mut rows = Vec::new();
    for r in csv_rows(snapshot, &GST_COLUMNS, &format!("{noun} file"))? {
        rows.push(GstControlRow {
            posted_on: r.date("Date")?,
            account_id: r.text("AccountID", false)?,
            account_name: r.text("AccountName", false)?,
            debit: r.money("Debit")?,
            credit: r.money("Credit")?,
            description: r.text("Description", true)?,
        });
    }
    if rows.is_empty() {
        return Err(format!(
            "{}: no {noun} rows were supplied.",
            safe_path(&snapshot.path)
        ));
    }
    Ok(rows)
}

fn parse_bank_rec_row(r: &CsvRow, path: &str) -> Result<BankRecRow> {
    let account_id = r.text("AccountID", false)?;
    let status = if r.values.contains_key("Status") {
        let status = r.text("Status", true)?;
        if !["", "RECONCILED", "DIFFERENCE", "UNVERIFIED"].contains(&status.as_str()) {
            return Err(format!(
                "{path}: row {} Status must be RECONCILED, DIFFERENCE, or UNVERIFIED.",
                r.number
            ));
        }
        status
    } else {
        String::new()
    };
    let unverified = status == "UNVERIFIED";
    let as_at = if r.values.contains_key("AsAtDate") && !r.text("AsAtDate", true)?.is_empty() {
        Some(r.date("AsAtDate")?)
    } else {
        None
    };
    let optional_money = |field: &str| {
        if unverified && r.text(field, true)?.is_empty() {
            Ok(Decimal::zero())
        } else {
            r.money(field)
        }
    };
    Ok(BankRecRow {
        account_id,
        statement_balance: optional_money("StatementBalance")?,
        gl_balance: optional_money("GLBalance")?,
        as_at,
        unverified,
        difference: status == "DIFFERENCE",
    })
}

pub fn load_bank_rec(snapshot: &SourceSnapshot) -> Result<Vec<BankRecRow>> {
    let path = safe_path(&snapshot.path);
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    for r in csv_rows_optional(
        snapshot,
        &BANK_COLUMNS,
        &["AsAtDate", "Status"],
        "Bank-rec file",
    )? {
        let row = parse_bank_rec_row(&r, &path)?;
        if !seen.insert(row.account_id.clone()) {
            return Err(format!(
                "{path}: duplicate AccountID {}.",
                pytext::repr(&row.account_id)
            ));
        }
        rows.push(row);
    }
    if rows.is_empty() {
        return Err(format!("{path}: no bank-rec rows were supplied."));
    }
    Ok(rows)
}

pub fn load_tie_out_matrix(snapshot: &SourceSnapshot) -> Result<Vec<TieOutRow>> {
    let path = safe_path(&snapshot.path);
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    for r in csv_rows(snapshot, &TIE_COLUMNS, "Tie-out file")? {
        let statement_line = r.text("StatementLine", false)?;
        if !seen.insert(statement_line.clone()) {
            return Err(format!(
                "{path}: duplicate StatementLine {}.",
                pytext::repr(&statement_line)
            ));
        }
        let status = r.text("Status", false)?;
        if !["TIED", "EXCEPTION", "UNSUPPORTED"].contains(&status.as_str()) {
            return Err(format!(
                "{path}: row {} Status must be TIED, EXCEPTION, or UNSUPPORTED.",
                r.number
            ));
        }
        let statement_amount = r.money("StatementAmount")?;
        rows.push(TieOutRow {
            statement_line,
            statement_amount,
            workpaper_ref: r.text("WorkpaperRef", status != "TIED")?,
            source_file: r.text("SourceFile", status != "TIED")?,
            status,
        });
    }
    if rows.is_empty() {
        return Err(format!("{path}: no tie-out rows were supplied."));
    }
    Ok(rows)
}

pub fn load_fs_mapping(snapshot: &SourceSnapshot) -> Result<Vec<FsMappingRow>> {
    let path = safe_path(&snapshot.path);
    let mut rows = Vec::new();
    let mut pairs = BTreeSet::new();
    let mut sides = BTreeMap::new();
    for r in csv_rows(snapshot, &MAPPING_COLUMNS, "Statement-mapping file")? {
        let statement_line = r.text("StatementLine", false)?;
        let account_id = r.text("AccountID", false)?;
        let credit = match r.text("NormalBalance", false)?.as_str() {
            "DEBIT" => false,
            "CREDIT" => true,
            _ => {
                return Err(format!(
                    "{path}: row {} NormalBalance must be DEBIT or CREDIT.",
                    r.number
                ));
            }
        };
        if !pairs.insert((statement_line.clone(), account_id.clone())) {
            return Err(format!(
                "{path}: duplicate mapping of AccountID {} to StatementLine {}.",
                pytext::repr(&account_id),
                pytext::repr(&statement_line)
            ));
        }
        if *sides.entry(statement_line.clone()).or_insert(credit) != credit {
            return Err(format!(
                "{path}: StatementLine {} has both DEBIT and CREDIT rows.",
                pytext::repr(&statement_line)
            ));
        }
        rows.push(FsMappingRow {
            statement_line,
            account_id,
            credit,
        });
    }
    if rows.is_empty() {
        return Err(format!("{path}: no statement-mapping rows were supplied."));
    }
    Ok(rows)
}

pub fn load_prior_findings(snapshot: &SourceSnapshot) -> Result<Vec<PriorFinding>> {
    let path = safe_path(&snapshot.path);
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    for r in csv_rows(snapshot, &PRIOR_COLUMNS, "Prior-findings file")? {
        let code = r.text("FindingCode", false)?;
        let slot = r.text("Slot", false)?;
        let status = r.text("Status", false)?;
        if !["OPEN", "CLEARED"].contains(&status.as_str()) {
            return Err(format!(
                "{path}: row {} Status must be OPEN or CLEARED.",
                r.number
            ));
        }
        if !seen.insert((code.clone(), slot.clone())) {
            return Err(format!(
                "{path}: duplicate prior finding {} / {}.",
                pytext::repr(&code),
                pytext::repr(&slot)
            ));
        }
        rows.push(PriorFinding {
            finding_code: code,
            slot,
            status,
        });
    }
    Ok(rows)
}

fn json(snapshot: &SourceSnapshot, note: bool) -> Result<Json> {
    let path = safe_path(&snapshot.path);
    let label = if note {
        "Review-note file"
    } else {
        "Self-review file"
    };
    let name = if note { "review note" } else { "self-review" };
    pyjson::loads(snapshot.text(label, true)?).map_err(|e| match e {
        LoadError::Invalid => format!("{path}: {name} is not valid JSON."),
        LoadError::DuplicateKey(key) => format!(
            "{path}: {name} could not be read (JSON member {} appears more than once.).",
            pytext::repr_os(&redact::credentials(&key.os_text()))
        ),
        LoadError::Crash(msg) if msg.contains("recursion") || msg.contains("Recursion") => {
            format!("{path}: {name} is nested too deeply to read.")
        }
        LoadError::Crash(msg) => format!(
            "{path}: {name} could not be read ({}).",
            redact::credentials(&msg)
        ),
    })
}

pub fn json_text(value: &Json) -> Option<String> {
    value.as_pystr()?.to_utf8()
}

fn checked_initials(value: &Json, name: &str, path: &str) -> Result<String> {
    let text = value
        .as_pystr()
        .map(|s| s.to_utf8().unwrap_or_else(|| s.os_text()))
        .unwrap_or_default();
    let trimmed_length = value.as_pystr().map_or(0, |s| {
        let start = s.0.iter().take_while(|&&cp| pytext::is_space(cp)).count();
        let end = s.0[start..]
            .iter()
            .rev()
            .take_while(|&&cp| pytext::is_space(cp))
            .count();
        s.0.len() - start - end
    });
    if value.as_pystr().is_none() || pytext::strip(&text).is_empty() || trimmed_length > 12 {
        return Err(format!(
            "{path}: {name} must be a non-empty string of at most 12 characters."
        ));
    }
    if value
        .as_pystr()
        .unwrap()
        .0
        .iter()
        .any(|cp| (0xd800..=0xdfff).contains(cp))
        || pytext::control_or_format(&text, false)
    {
        return Err(format!(
            "{path}: {name} contains a control or formatting character."
        ));
    }
    Ok(redact::credentials(pytext::strip(&text)))
}

fn non_empty_str(value: &Json, label: &str, path: &str) -> Result<String> {
    let Some(text) = json_text(value) else {
        return Err(format!("{path}: {label} must be a non-empty string."));
    };
    let trimmed = pytext::strip(&text);
    if trimmed.is_empty() || pytext::control_or_format(trimmed, false) {
        return Err(format!("{path}: {label} must be a non-empty string."));
    }
    Ok(redact::credentials(trimmed))
}

fn parse_string_list(document: &Json, key: &str, path: &str) -> Result<Vec<String>> {
    let Some(list) = document.get(key) else {
        return Ok(Vec::new());
    };
    let Json::Array(entries) = list else {
        return Err(format!("{path}: {key} must be a list of strings."));
    };
    entries
        .iter()
        .enumerate()
        .map(|(i, item)| non_empty_str(item, &format!("{key}[{i}]"), path))
        .collect()
}

fn parse_self_review_items(document: &Json, path: &str) -> Result<Vec<SelfReviewItem>> {
    let Some(list) = document.get("items") else {
        return Ok(Vec::new());
    };
    let Json::Array(entries) = list else {
        return Err(format!("{path}: items must be a list of objects."));
    };
    entries
        .iter()
        .enumerate()
        .map(|(i, entry)| parse_one_item(entry, i, path))
        .collect()
}

fn parse_one_item(entry: &Json, index: usize, path: &str) -> Result<SelfReviewItem> {
    let required = ["name", "answer", "covers"];
    let with_artefact = ["name", "answer", "covers", "requires_artefact"];
    if !entry.has_exact_keys(&required) && !entry.has_exact_keys(&with_artefact) {
        return Err(format!(
            "{path}: items[{index}] must contain name, answer, covers, and optional requires_artefact."
        ));
    }
    let name = non_empty_str(entry.at("name"), &format!("items[{index}].name"), path)?;
    let Json::Bool(answer) = entry.at("answer") else {
        return Err(format!(
            "{path}: items[{index}].answer must be a JSON boolean."
        ));
    };
    let covers = parse_string_list(entry, "covers", path)?;
    if covers.is_empty() {
        return Err(format!("{path}: items[{index}].covers must not be empty."));
    }
    let requires_artefact = entry
        .get("requires_artefact")
        .map(|v| {
            let file = non_empty_str(v, &format!("items[{index}].requires_artefact"), path)?;
            crate::report::validate_evidence_file(&file)
                .and_then(|()| {
                    if file.contains('/') {
                        Err("must name a file at the top of the pack directory.".into())
                    } else {
                        Ok(())
                    }
                })
                .map_err(|e| format!("{path}: items[{index}].requires_artefact {e}"))?;
            Ok::<_, String>(file)
        })
        .transpose()?;
    Ok(SelfReviewItem {
        name,
        answer: *answer,
        covers,
        requires_artefact,
    })
}

fn self_review_keys_valid(value: &Json, profile: &str) -> bool {
    const REQUIRED: [&str; 5] = [
        "preparer_initials",
        "prepared_on",
        "engagement_type",
        "period_end",
        "assertions",
    ];
    const OPTIONAL: [&str; 2] = ["items", "schedules"];
    // An ias pack has no bank reconciliation slot, so it may not declare bank accounts.
    const BANK: [&str; 2] = ["bank_accounts", "bank_evidence_searched"];
    const BAS_METADATA: [&str; 2] = ["reporting_method", "submission_stage"];
    let Some(pairs) = value.as_object() else {
        return false;
    };
    let keys: BTreeSet<_> = pairs.iter().filter_map(|(k, _)| k.to_utf8()).collect();
    keys.len() == pairs.len()
        && REQUIRED.iter().all(|k| keys.contains(*k))
        && keys.iter().all(|k| {
            REQUIRED.contains(&k.as_str())
                || OPTIONAL.contains(&k.as_str())
                || (BANK.contains(&k.as_str()) && profile != "ias")
                || (k == "period_start" && matches!(profile, "bas" | "ias"))
                || (BAS_METADATA.contains(&k.as_str()) && profile == "bas")
        })
}

fn parse_bas_enum<T: Copy>(
    value: &Json,
    key: &str,
    allowed: &[(&str, T)],
    path: &str,
) -> Result<Option<T>> {
    let Some(raw) = value.get(key) else {
        return Ok(None);
    };
    let text = raw
        .as_pystr()
        .map(|s| s.os_text())
        .ok_or_else(|| format!("{path}: {key} must be a string."))?;
    allowed
        .iter()
        .find_map(|&(name, variant)| (name == text.as_str()).then_some(variant))
        .map(Some)
        .ok_or_else(|| {
            let names: Vec<_> = allowed.iter().map(|&(name, _)| name).collect();
            format!(
                "{path}: {key} must be one of {}; got {}.",
                names.join(", "),
                redact::credentials(&pytext::repr(&text))
            )
        })
}

/// What the gate reads from xero-trial-balance-export's manifest: the SHA-256 of the
/// CSV it describes, and the organisation's currency and GST basis, which a manifest
/// written before the exporter read them lacks.
pub struct TbManifest {
    pub sha256: String,
    pub base_currency: Option<String>,
    pub gst_basis: Option<String>,
}

pub fn load_tb_manifest(snapshot: &SourceSnapshot) -> Result<TbManifest> {
    let path = safe_path(&snapshot.path);
    let refused = || {
        format!(
            "{path}: trial balance manifest is not an xero-source-manifest.v1 from xero-trial-balance-export."
        )
    };
    let value =
        pyjson::loads(snapshot.text("Trial balance manifest", true)?).map_err(|_| refused())?;
    let text = |value: Option<&Json>| {
        value
            .and_then(Json::as_pystr)
            .map(|s| s.os_text())
            .filter(|s| !pytext::strip(s).is_empty())
    };
    let is = |key: &str, expected: &str| value.get(key).is_some_and(|v| v.is_str(expected));
    if !is("schema_version", "xero-source-manifest.v1")
        || !is("source_system", "xero-trial-balance-export")
    {
        return Err(refused());
    }
    let sha256 = text(value.get("export").and_then(|e| e.get("sha256"))).ok_or_else(refused)?;
    let organisation = |key: &str| {
        text(value.get("organisation").and_then(|o| o.get(key))).map(|s| redact::credentials(&s))
    };
    Ok(TbManifest {
        sha256,
        base_currency: organisation("base_currency"),
        gst_basis: organisation("gst_basis"),
    })
}

#[expect(clippy::too_many_lines, reason = "validates every self-review field")]
pub fn load_self_review(snapshot: &SourceSnapshot, profile: &str) -> Result<SelfReview> {
    let path = safe_path(&snapshot.path);
    let value = json(snapshot, false)?;
    // Only the bas and ias profiles read period_start, so only they may declare one: a
    // key another profile ignored would look checked. The refusal keeps the
    // baseline's wording, which the differential compares byte for byte.
    if !self_review_keys_valid(&value, profile) {
        return Err(format!(
            "{path}: self-review must contain exactly preparer_initials, prepared_on, engagement_type, period_end, and assertions."
        ));
    }
    let declares_start = value.get("period_start").is_some();
    let initials = checked_initials(value.at("preparer_initials"), "preparer_initials", &path)?;
    if !value.at("engagement_type").is_str(profile) {
        return Err(format!(
            "{path}: engagement_type must match the selected profile {}.",
            pytext::repr(profile)
        ));
    }
    let prepared = value
        .at("prepared_on")
        .as_pystr()
        .map(|s| s.os_text())
        .ok_or_else(|| format!("{path}: prepared_on must be an ISO date string."))?;
    let period = value
        .at("period_end")
        .as_pystr()
        .map(|s| s.os_text())
        .ok_or_else(|| format!("{path}: period_end must be an ISO date string."))?;
    let prepared_on = parse_iso_date(&prepared, "prepared_on", &snapshot.path, None)?;
    let period_end = parse_iso_date(&period, "period_end", &snapshot.path, None)?;
    if prepared_on < period_end {
        return Err(format!(
            "{path}: prepared_on {} is earlier than period_end {}.",
            prepared_on.iso(),
            period_end.iso()
        ));
    }
    let period_start = if declares_start {
        let start = value
            .at("period_start")
            .as_pystr()
            .map(|s| s.os_text())
            .ok_or_else(|| format!("{path}: period_start must be an ISO date string."))?;
        let start = parse_iso_date(&start, "period_start", &snapshot.path, None)?;
        if start > period_end {
            return Err(format!(
                "{path}: period_start {} is later than period_end {}.",
                start.iso(),
                period_end.iso()
            ));
        }
        Some(start)
    } else {
        None
    };
    let assertions = value.at("assertions");
    if !assertions.has_exact_keys(&ASSERTIONS) {
        return Err(format!(
            "{path}: assertions must contain exactly {}.",
            ASSERTIONS.join(", ")
        ));
    }
    let assertions = ASSERTIONS
        .into_iter()
        .map(|name| match assertions.at(name) {
            Json::Bool(value) => Ok((name.into(), *value)),
            _ => Err(format!("{path}: assertions.{name} must be a JSON boolean.")),
        })
        .collect::<Result<Vec<_>>>()?;
    let items = parse_self_review_items(&value, &path)?;
    let schedules = parse_string_list(&value, "schedules", &path)?;
    for schedule in &schedules {
        crate::engine::controls::schedule_evidence_file(schedule)
            .ok_or_else(|| format!("{path}: unknown schedule {}.", pytext::repr(schedule)))?;
    }
    let bank_accounts = parse_string_list(&value, "bank_accounts", &path)?;
    let bank_evidence_searched = parse_string_list(&value, "bank_evidence_searched", &path)?;
    let reporting_method = parse_bas_enum(
        &value,
        "reporting_method",
        &[
            ("simpler", BasReportingMethod::Simpler),
            ("full", BasReportingMethod::Full),
        ],
        &path,
    )?;
    let submission_stage = parse_bas_enum(
        &value,
        "submission_stage",
        &[
            ("draft", BasSubmissionStage::Draft),
            ("lodged", BasSubmissionStage::Lodged),
        ],
        &path,
    )?;
    Ok(SelfReview {
        preparer_initials: initials,
        prepared_on,
        engagement_type: profile.into(),
        period_end,
        period_start,
        assertions,
        items,
        schedules,
        bank_accounts,
        bank_evidence_searched,
        reporting_method,
        submission_stage,
    })
}

pub fn load_reviewer_acknowledgement(
    path: Option<&Path>,
) -> Result<Option<ReviewerAcknowledgement>> {
    let Some(path) = path else {
        return Ok(None);
    };
    let snapshot = SourceSnapshot::capture(path, "Review-note file")?;
    let value = json(&snapshot, true)?;
    let path_text = safe_path(path);
    if !value.has_exact_keys(&["reviewer_initials", "reviewed_on", "comment"]) {
        return Err(format!(
            "{path_text}: review note must contain exactly reviewer_initials, reviewed_on, and comment."
        ));
    }
    let initials = checked_initials(
        value.at("reviewer_initials"),
        "reviewer_initials",
        &path_text,
    )?;
    let comment_value = value
        .at("comment")
        .as_pystr()
        .ok_or_else(|| format!("{path_text}: comment must be a non-empty string."))?;
    let comment = comment_value
        .to_utf8()
        .unwrap_or_else(|| comment_value.os_text());
    if pytext::strip(&comment).is_empty() {
        return Err(format!("{path_text}: comment must be a non-empty string."));
    }
    if comment_value
        .0
        .iter()
        .any(|cp| (0xd800..=0xdfff).contains(cp))
        || pytext::control_or_format(&comment, true)
    {
        return Err(format!(
            "{path_text}: comment contains a control or formatting character."
        ));
    }
    let reviewed = value
        .at("reviewed_on")
        .as_pystr()
        .map(|s| s.os_text())
        .ok_or_else(|| format!("{path_text}: reviewed_on must be an ISO date string."))?;
    let reviewed_on = parse_iso_date(&reviewed, "reviewed_on", path, None)?;
    Ok(Some(ReviewerAcknowledgement {
        reviewer_initials: initials,
        reviewed_on,
        comment: redact::credentials(pytext::strip(&comment)),
    }))
}
