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
    pyjson::{self, LoadError},
    pypath, pytext, redact,
};
use std::{
    collections::{BTreeMap, BTreeSet},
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
pub const MAPPING_COLUMNS: [&str; 2] = ["AccountID", "ReviewGroup"];
pub const MAPPING_POLICY_COLUMNS: [&str; 2] = ["Section", "ReviewGroup"];
pub const BALANCE_POLICY_COLUMNS: [&str; 3] = ["AccountID", "ExpectedBalance", "ExpectMovement"];
pub const SUBLEDGER_COLUMNS: [&str; 3] = ["Tenant", "AccountID", "SubledgerBalance"];
pub const GST_MAPPING_COLUMNS: [&str; 2] = ["AccountID", "GSTClass"];
pub const GST_SETTLEMENT_COLUMNS: [&str; 2] = ["Reference", "Amount"];
pub const GST_SIDED_SETTLEMENT_COLUMNS: [&str; 3] = ["Reference", "Amount", "Side"];
pub const CONTACT_COLUMNS: [&str; 3] = ["ContactID", "Name", "ABN"];
#[derive(Clone, Debug)]
pub struct SourceSnapshot {
    pub path: PathBuf,
    pub content: Vec<u8>,
    pub sha256: String,
}

pub(crate) fn open_error(error: std::io::Error, path: &Path, label: &str) -> String {
    let text = pypath::text(path);
    if error.kind() == std::io::ErrorKind::NotFound {
        format!("{label} does not exist: {text}.")
    } else {
        format!("{label} could not be read: {text} ({error}).")
    }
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
        let content = crate::beneath::read(path).map_err(|e| open_error(e, path, label))?;
        Ok(Self::new(path, content))
    }
    /// The content as UTF-8 without a leading byte order mark.
    pub fn text(&self, label: &str) -> Result<&str> {
        let text = std::str::from_utf8(&self.content).map_err(|_| {
            format!(
                "{label} could not be read as UTF-8: {}.",
                pypath::text(&self.path)
            )
        })?;
        Ok(text.strip_prefix('\u{feff}').unwrap_or(text))
    }
}

pub fn parse_iso_date(value: &str, field: &str, path: &Path, row: Option<usize>) -> Result<Date> {
    let bytes = value.as_bytes();
    let calendar = bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit());
    if calendar && let Some(date) = isodate::date_fromisoformat(value) {
        return Ok(date);
    }
    let where_ = row.map_or(String::new(), |n| format!("row {n} "));
    Err(format!(
        "{}:{where_}{field} must be an ISO date.",
        pypath::text(path)
    )
    .replace(": ", ":"))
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
            pypath::text(path),
            redact::credentials(&pytext::repr(raw))
        )
    };
    if !accounting_number(raw) {
        return Err(invalid());
    }
    Decimal::parse(&raw.replace(['$', ','], "")).map_err(|_| invalid())
}

pub(crate) struct CsvRow {
    pub number: usize,
    pub values: BTreeMap<String, Option<String>>,
    pub path: PathBuf,
}

impl CsvRow {
    pub fn text(&self, field: &str, empty: bool) -> Result<String> {
        input_text(
            self.values[field].as_deref(),
            field,
            self.number,
            &self.path,
            empty,
        )
    }
    pub fn money(&self, field: &str) -> Result<Decimal> {
        parse_money(
            self.values[field].as_deref(),
            field,
            self.number,
            &self.path,
        )
    }
    pub fn date(&self, field: &str) -> Result<Date> {
        parse_iso_date(
            &self.text(field, false)?,
            field,
            &self.path,
            Some(self.number),
        )
    }
    pub fn check_currency(&self, currency: &str) -> Result<()> {
        if self.text("Currency", false)? != currency {
            return Err(format!(
                "{}: row {} is not in the declared --currency {}.",
                pypath::text(&self.path),
                self.number,
                pytext::repr(currency)
            ));
        }
        Ok(())
    }
}

pub(crate) fn input_text(
    value: Option<&str>,
    field: &str,
    row: usize,
    path: &Path,
    empty: bool,
) -> Result<String> {
    let text = pytext::strip(value.unwrap_or(""));
    if text.is_empty() && !empty {
        return Err(format!(
            "{}: row {row} has an empty {field}.",
            pypath::text(path)
        ));
    }
    if pytext::control_or_format(text, false) {
        return Err(format!(
            "{}: row {row} {field} contains a control or formatting character.",
            pypath::text(path)
        ));
    }
    // Identifiers and tenants join rows within and across runs, and a marker's
    // number holds for one run only.
    if redact::joins(field) {
        if text.contains(redact::MARKER) {
            return Err(format!(
                "{}: row {row} {field} holds a redaction marker; marker numbers restart in each run, so it cannot be matched.",
                pypath::text(path)
            ));
        }
        if redact::identifier(text) {
            return Ok(text.to_owned());
        }
    }
    Ok(redact::credentials(text))
}

pub(crate) fn json_input_text(
    value: &pyjson::Json,
    field: &str,
    row: usize,
    path: &Path,
    empty: bool,
) -> Result<String> {
    let points = value.as_pystr().expect("validated text member");
    if points.0.iter().any(|&cp| (0xd800..=0xdfff).contains(&cp)) {
        return Err(format!(
            "{}: row {row} {field} contains a control or formatting character.",
            pypath::text(path)
        ));
    }
    input_text(points.to_utf8().as_deref(), field, row, path, empty)
}

pub(crate) struct CsvRows<'a> {
    reader: DictReader<'a>,
    headers: Vec<String>,
    path: PathBuf,
    label: String,
}

impl Iterator for CsvRows<'_> {
    type Item = Result<CsvRow>;

    fn next(&mut self) -> Option<Self::Item> {
        let row = self.reader.next()?;
        let number = self.reader.line_num();
        Some(
            row.map_err(|error| {
                format!(
                    "{}: {} is not valid CSV: {error}.",
                    pypath::text(&self.path),
                    self.label
                )
            })
            .and_then(|row| {
                if row.has_extra {
                    return Err(format!(
                        "{}: row {number} has more fields than its header.",
                        pypath::text(&self.path)
                    ));
                }
                Ok(CsvRow {
                    number,
                    values: self.headers.iter().cloned().zip(row.values).collect(),
                    path: self.path.clone(),
                })
            }),
        )
    }
}

pub(crate) fn check_csv_headers(
    fieldnames: Option<&[String]>,
    required: &[&str],
    path: &Path,
) -> Result<Vec<usize>> {
    let text_path = pypath::text(path);
    let headers = fieldnames.ok_or_else(|| format!("{text_path}: CSV has no header row."))?;
    let mut seen = BTreeSet::new();
    let duplicates: BTreeSet<_> = headers
        .iter()
        .filter(|name| !seen.insert(name.as_str()))
        .cloned()
        .collect();
    if !duplicates.is_empty() {
        return Err(format!(
            "{text_path}: duplicate column heading(s): {}.",
            redact::credentials(&duplicates.into_iter().collect::<Vec<_>>().join(", "))
        ));
    }
    let expected: BTreeSet<_> = required.iter().copied().collect();
    let actual: BTreeSet<_> = headers.iter().map(String::as_str).collect();
    let missing: Vec<_> = expected.difference(&actual).copied().collect();
    let unexpected: Vec<_> = actual.difference(&expected).copied().collect();
    let mut detail = Vec::new();
    if !missing.is_empty() {
        detail.push(format!("missing {}", missing.join(", ")));
    }
    if !unexpected.is_empty() {
        detail.push(format!("unexpected {}", unexpected.join(", ")));
    }
    if !detail.is_empty() {
        return Err(format!(
            "{text_path}: canonical schema mismatch ({}).",
            redact::credentials(&detail.join("; "))
        ));
    }
    Ok(required
        .iter()
        .map(|name| headers.iter().position(|h| h == name).unwrap())
        .collect())
}

pub(crate) fn csv_rows<'a>(
    snapshot: &'a SourceSnapshot,
    required: &[&str],
    label: &str,
) -> Result<CsvRows<'a>> {
    let path = pypath::text(&snapshot.path);
    let reader = DictReader::new(snapshot.text(label)?)
        .map_err(|error| format!("{path}: {label} is not valid CSV: {error}."))?;
    check_csv_headers(reader.fieldnames.as_deref(), required, &snapshot.path)?;
    Ok(CsvRows {
        headers: reader.fieldnames.clone().unwrap(),
        reader,
        path: snapshot.path.clone(),
        label: label.into(),
    })
}

pub fn load_canonical_tb(snapshot: &SourceSnapshot) -> Result<Vec<TrialBalanceRow>> {
    let path = pypath::text(&snapshot.path);
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    for r in csv_rows(snapshot, &TB_COLUMNS, "Trial-balance file")? {
        let r = r?;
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

pub fn load_mapping(snapshot: Option<&SourceSnapshot>) -> Result<BTreeMap<String, String>> {
    let Some(snapshot) = snapshot else {
        return Ok(BTreeMap::new());
    };
    let mut mapping = BTreeMap::new();
    for row in csv_rows(snapshot, &MAPPING_COLUMNS, "Mapping file")? {
        let row = row?;
        let id = row.text("AccountID", false)?;
        let group = row.text("ReviewGroup", false)?;
        if mapping.insert(id.clone(), group).is_some() {
            return Err(format!(
                "{}: duplicate AccountID {}.",
                pypath::text(&snapshot.path),
                pytext::repr(&id)
            ));
        }
    }
    Ok(mapping)
}

pub fn load_mapping_policy(
    snapshot: &SourceSnapshot,
) -> Result<BTreeMap<String, BTreeSet<String>>> {
    let mut policy: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for row in csv_rows(snapshot, &MAPPING_POLICY_COLUMNS, "Mapping policy")? {
        let row = row?;
        let section = row.text("Section", false)?;
        let group = row.text("ReviewGroup", false)?;
        if !policy
            .entry(group.clone())
            .or_default()
            .insert(section.clone())
        {
            return Err(format!(
                "{}: row {} repeats Section={}, ReviewGroup={}.",
                pypath::text(&snapshot.path),
                row.number,
                pytext::repr(&section),
                pytext::repr(&group)
            ));
        }
    }
    if policy.is_empty() {
        return Err(format!(
            "{}: mapping policy has no permitted pairs.",
            pypath::text(&snapshot.path)
        ));
    }
    Ok(policy)
}

pub fn load_balance_policy(snapshot: &SourceSnapshot) -> Result<BTreeMap<String, (String, bool)>> {
    let path = pypath::text(&snapshot.path);
    let text = snapshot.text("Balance policy")?;
    let rows = crate::pycsv::Reader::strict(text)
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|error| format!("{path}: balance policy is not valid CSV: {error}."))?;
    if rows.iter().flatten().any(|value| value.contains('"')) {
        return Err(format!(
            "{path}: balance policy values must not contain quote characters."
        ));
    }
    let mut policy = BTreeMap::new();
    for row in csv_rows(snapshot, &BALANCE_POLICY_COLUMNS, "Balance policy")? {
        let row = row?;
        let id = row.text("AccountID", false)?;
        let expected = row.text("ExpectedBalance", false)?;
        let movement = row.text("ExpectMovement", false)?;
        if !["debit", "credit", "nil", "any"].contains(&expected.as_str()) {
            return Err(format!(
                "{path}: row {} ExpectedBalance {} is not one of debit, credit, nil, any.",
                row.number,
                pytext::repr(&expected)
            ));
        }
        if !["yes", "no"].contains(&movement.as_str()) {
            return Err(format!(
                "{path}: row {} ExpectMovement {} is not yes or no.",
                row.number,
                pytext::repr(&movement)
            ));
        }
        if policy
            .insert(id.clone(), (expected, movement == "yes"))
            .is_some()
        {
            return Err(format!(
                "{path}: duplicate AccountID {}.",
                pytext::repr(&id)
            ));
        }
    }
    if policy.is_empty() {
        return Err(format!("{path}: balance policy has no accounts."));
    }
    Ok(policy)
}

pub fn load_gst_mapping(snapshot: &SourceSnapshot) -> Result<BTreeMap<String, GstClass>> {
    let path = pypath::text(&snapshot.path);
    let mut mapping = BTreeMap::new();
    for row in csv_rows(snapshot, &GST_MAPPING_COLUMNS, "GST mapping")? {
        let row = row?;
        let id = row.text("AccountID", false)?;
        let name = row.text("GSTClass", false)?;
        let class = GstClass::parse(&name).ok_or_else(|| {
            format!(
                "{path}: row {} GSTClass {} is not one of taxable_sales, creditable_purchases, non_creditable, gst_free, input_taxed, bas_excluded, mixed, gst, gst_collected, gst_paid.",
                row.number,
                pytext::repr(&name)
            )
        })?;
        if mapping.insert(id.clone(), class).is_some() {
            return Err(format!(
                "{path}: duplicate AccountID {}.",
                pytext::repr(&id)
            ));
        }
    }
    let has = |wanted: GstClass| mapping.values().any(|class| *class == wanted);
    let sided = has(GstClass::GstCollected) || has(GstClass::GstPaid);
    if sided && has(GstClass::Gst) {
        return Err(format!(
            "{path}: GST mapping classes accounts both gst and gst_collected or gst_paid; class every GST account gst, or split them all into gst_collected and gst_paid."
        ));
    }
    if sided && !(has(GstClass::GstCollected) && has(GstClass::GstPaid)) {
        return Err(format!(
            "{path}: GST mapping splits GST by side but classes no account gst_collected or no account gst_paid, so one side has no recorded GST to compare."
        ));
    }
    if !sided && !has(GstClass::Gst) {
        return Err(format!(
            "{path}: GST mapping classes no account gst, so there is no recorded GST to compare."
        ));
    }
    Ok(mapping)
}

/// A contacts export: each contact once by `ContactID`, with a name and an
/// ABN that may be blank. The ABN is checked later, as a finding, not here.
pub fn load_contacts(snapshot: &SourceSnapshot) -> Result<Vec<Contact>> {
    let mut ids = BTreeSet::new();
    let mut contacts = Vec::new();
    for row in csv_rows(snapshot, &CONTACT_COLUMNS, "Contacts file")? {
        let row = row?;
        let id = row.text("ContactID", false)?;
        if !ids.insert(id.clone()) {
            return Err(format!(
                "{}: duplicate ContactID {}.",
                pypath::text(&snapshot.path),
                pytext::repr(&id)
            ));
        }
        contacts.push(Contact {
            id,
            name: row.text("Name", false)?,
            abn: row.text("ABN", true)?,
        });
    }
    Ok(contacts)
}

/// The declared BAS payments, refunds and clearing journals in the GST
/// accounts, each as its net debit to them and, with a `Side` column, the side
/// (`collected` or `paid`) it was posted to. A header alone declares none.
pub fn load_gst_settlements(snapshot: &SourceSnapshot) -> Result<GstSettlements> {
    let label = "GST settlements file";
    let (sided, rows) = match csv_rows(snapshot, &GST_SIDED_SETTLEMENT_COLUMNS, label) {
        Ok(rows) => (true, rows),
        Err(_) => (false, csv_rows(snapshot, &GST_SETTLEMENT_COLUMNS, label)?),
    };
    let mut references = BTreeSet::new();
    let mut settlements = GstSettlements {
        sided,
        rows: Vec::new(),
    };
    for row in rows {
        let row = row?;
        let reference = row.text("Reference", false)?;
        if !references.insert(reference.clone()) {
            return Err(format!(
                "{}: duplicate Reference {}.",
                pypath::text(&snapshot.path),
                pytext::repr(&reference)
            ));
        }
        let side = if sided {
            let name = row.text("Side", false)?;
            Some(match name.as_str() {
                "collected" => GstClass::GstCollected,
                "paid" => GstClass::GstPaid,
                _ => {
                    return Err(format!(
                        "{}: row {} Side {} is not one of collected, paid.",
                        pypath::text(&snapshot.path),
                        row.number,
                        pytext::repr(&name)
                    ));
                }
            })
        } else {
            None
        };
        settlements.rows.push((side, row.money("Amount")?));
    }
    Ok(settlements)
}

pub fn load_subledger(
    snapshot: Option<&SourceSnapshot>,
) -> Result<BTreeMap<(String, String), Decimal>> {
    let Some(snapshot) = snapshot else {
        return Ok(BTreeMap::new());
    };
    let mut result = BTreeMap::new();
    for row in csv_rows(snapshot, &SUBLEDGER_COLUMNS, "Subledger file")? {
        let row = row?;
        let tenant = row.text("Tenant", false)?;
        let id = row.text("AccountID", false)?;
        if result.contains_key(&(tenant.clone(), id.clone())) {
            return Err(format!(
                "{}: duplicate subledger key Tenant={}, AccountID={}.",
                pypath::text(&snapshot.path),
                pytext::repr(&tenant),
                pytext::repr(&id)
            ));
        }
        result.insert((tenant, id), row.money("SubledgerBalance")?);
    }
    Ok(result)
}

fn strip_points(points: &[u32]) -> &[u32] {
    let start = points
        .iter()
        .position(|&cp| !pytext::is_space(cp))
        .unwrap_or(points.len());
    let end = points
        .iter()
        .rposition(|&cp| !pytext::is_space(cp))
        .map_or(start, |n| n + 1);
    &points[start..end]
}

#[expect(
    clippy::too_many_lines,
    reason = "validates every acknowledgement field"
)]
pub fn load_reviewer_acknowledgement(
    snapshot: Option<&SourceSnapshot>,
) -> Result<Option<ReviewerAcknowledgement>> {
    let Some(snapshot) = snapshot else {
        return Ok(None);
    };
    let path = pypath::text(&snapshot.path);
    let payload =
        pyjson::loads(snapshot.text("Review-note file")?).map_err(|error| match error {
            LoadError::Invalid => format!("{path}: review note is not valid JSON."),
            LoadError::DuplicateKey(key) => format!(
                "{path}: review note could not be read (JSON member {} appears more than once.).",
                pytext::repr_os(&redact::credentials(&key.os_text()))
            ),
            LoadError::Crash(reason)
                if reason.contains("recursion") || reason.contains("nested") =>
            {
                format!("{path}: review note is nested too deeply to read.")
            }
            LoadError::Crash(reason) => {
                format!("{path}: review note could not be read ({reason}).")
            }
        })?;
    if !payload.has_exact_keys(&["reviewer_initials", "reviewed_on", "comment"]) {
        return Err(format!(
            "{path}: review note must contain exactly reviewer_initials, reviewed_on, and comment."
        ));
    }
    let initials_error = || {
        format!("{path}: reviewer_initials must be a non-empty string of at most 12 characters.")
    };
    let initials = payload
        .at("reviewer_initials")
        .as_pystr()
        .ok_or_else(initials_error)?;
    let stripped_initials = strip_points(&initials.0);
    if stripped_initials.is_empty() || stripped_initials.len() > 12 {
        return Err(initials_error());
    }
    let comment_error = || format!("{path}: comment must be a non-empty string.");
    let comment = payload.at("comment").as_pystr().ok_or_else(comment_error)?;
    let stripped_comment = strip_points(&comment.0);
    if stripped_comment.is_empty() {
        return Err(comment_error());
    }
    if initials
        .0
        .iter()
        .any(|&cp| pytext::control_or_format_point(cp, false))
    {
        return Err(format!(
            "{path}: reviewer_initials contains a control or formatting character."
        ));
    }
    if comment
        .0
        .iter()
        .any(|&cp| pytext::control_or_format_point(cp, true))
    {
        return Err(format!(
            "{path}: comment contains a control or formatting character."
        ));
    }
    let reviewed_on = payload
        .at("reviewed_on")
        .as_pystr()
        .ok_or_else(|| format!("{path}: reviewed_on must be an ISO date string."))?
        .to_utf8()
        .unwrap_or_default();
    let reviewed_on = parse_iso_date(&reviewed_on, "reviewed_on", &snapshot.path, None)?;
    let literal = |points: &[u32]| {
        points
            .iter()
            .map(|&cp| char::from_u32(cp).expect("validated JSON text"))
            .collect::<String>()
    };
    Ok(Some(ReviewerAcknowledgement {
        reviewer_initials: redact::credentials(&literal(stripped_initials)),
        reviewed_on,
        comment: redact::credentials(&literal(stripped_comment)),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn snapshot(text: &str) -> SourceSnapshot {
        SourceSnapshot::new(Path::new("input.csv"), text.as_bytes().to_vec())
    }

    #[test]
    fn snapshot_parsing_and_provenance_survive_source_replacement() {
        let temporary = crate::test_support::TempDir::new();
        let path = temporary.join("source.csv");
        let bytes =
            fs::read(crate::test_support::examples().join("current_trial_balance.csv")).unwrap();
        fs::write(&path, &bytes).unwrap();
        let captured = SourceSnapshot::capture(&path, "Trial-balance file").unwrap();
        fs::write(&path, b"broken input").unwrap();
        assert_eq!(captured.content, bytes);
        assert_eq!(captured.sha256, crate::sha256(&bytes));
        assert!(!load_canonical_tb(&captured).unwrap().is_empty());
        assert!(
            load_canonical_tb(&SourceSnapshot::capture(&path, "Trial-balance file").unwrap())
                .is_err()
        );
    }

    #[test]
    fn source_snapshot_reports_an_existing_directory_as_unreadable() {
        let temporary = crate::test_support::TempDir::new();
        let path = temporary.join("source.csv");
        fs::create_dir(&path).unwrap();
        let error = SourceSnapshot::capture(&path, "Trial-balance file").unwrap_err();
        assert!(
            error.starts_with(&format!(
                "Trial-balance file could not be read: {} (",
                pypath::text(&path)
            )),
            "{error}"
        );
    }

    #[test]
    fn debit_amounts_refuse_a_second_decimal_separator() {
        let error = parse_money(Some("12.3.4"), "Debit", 2, Path::new("input.csv")).unwrap_err();
        assert_eq!(error, "input.csv: row 2 has invalid Debit: '12.3.4'.");
    }

    #[test]
    fn validation_precedence_and_strict_balance_policy_match_the_source() {
        let header = TB_COLUMNS.join(",");
        let input = format!(
            "{header}\n2026-03-31,Demo,Assets,A,B,001,invalid,0,0,0\n{}",
            "x".repeat(131_073)
        );
        let error = load_canonical_tb(&snapshot(&input)).unwrap_err();
        assert_eq!(error, "input.csv: row 2 has invalid Debit: 'invalid'.");
        let valid = snapshot("AccountID,ExpectedBalance,ExpectMovement\n\"ACCT,1\",debit,yes\n");
        assert_eq!(
            load_balance_policy(&valid).unwrap()["ACCT,1"],
            ("debit".into(), true)
        );
        for input in [
            "AccountID,ExpectedBalance,ExpectMovement\n\"open",
            "AccountID,ExpectedBalance,ExpectMovement\n\"ACCT\"stray,debit,yes\n",
        ] {
            assert!(
                load_balance_policy(&snapshot(input))
                    .unwrap_err()
                    .contains("balance policy is not valid CSV")
            );
        }
    }

    #[test]
    fn acknowledgements_preserve_literal_unicode_and_refuse_surrogates_and_duplicate_members() {
        let valid = snapshot(
            "{\"reviewer_initials\":\"RD\",\"reviewed_on\":\"2026-03-31\",\"comment\":\"Literal \u{10f7ff}\u{10f800}\\nreview\"}",
        );
        assert_eq!(
            load_reviewer_acknowledgement(Some(&valid))
                .unwrap()
                .unwrap()
                .comment,
            "Literal \u{10f7ff}\u{10f800}\nreview"
        );
        let surrogate =
            snapshot(r#"{"reviewer_initials":"RD","reviewed_on":"2026-03-31","comment":"\ud800"}"#);
        assert!(
            load_reviewer_acknowledgement(Some(&surrogate))
                .unwrap_err()
                .contains("comment contains a control or formatting character")
        );
        let duplicate = snapshot(
            r#"{"reviewer_initials":"RD","reviewed_on":"2026-03-31","comment":"first","comment":"second"}"#,
        );
        assert_eq!(
            load_reviewer_acknowledgement(Some(&duplicate)).unwrap_err(),
            "input.csv: review note could not be read (JSON member 'comment' appears more than once.)."
        );
    }

    #[test]
    fn a_json_id_member_keeps_hexadecimal_ids_and_refuses_markers() {
        let path = Path::new("evidence.json");
        let hex = concat!("9f86d081884c7d659a2f", "eaa0c55ad015");
        let read = |field: &str, text: &str| {
            json_input_text(&pyjson::Json::str(text), field, 1, path, false)
        };
        assert_eq!(read("transaction_id", hex).as_deref(), Ok(hex));
        assert_eq!(read("tenant", hex).as_deref(), Ok(hex));
        assert_ne!(read("purpose", hex).as_deref(), Ok(hex));
        assert_eq!(
            read("current_account_id", "[REDACTED credential 1]").unwrap_err(),
            "evidence.json: row 1 current_account_id holds a redaction marker; marker numbers restart in each run, so it cannot be matched."
        );
    }

    #[test]
    fn an_acknowledgement_comment_is_redacted() {
        let note = snapshot(concat!(
            r#"{"reviewer_initials":"pw Ab1c","reviewed_on":"2026-03-31","#,
            r#""comment":"Portal PW: Wombat77"#,
            r#"plum"}"#
        ));
        crate::redact::begin();
        let read = load_reviewer_acknowledgement(Some(&note)).unwrap().unwrap();
        assert_eq!(read.reviewer_initials, "pw [REDACTED credential 1]");
        assert_eq!(read.comment, "Portal PW: [REDACTED credential 2]");
    }

    #[test]
    fn a_duplicated_member_name_is_redacted_from_the_refusal() {
        let member = concat!("token=Wombat77", "plum");
        let note = snapshot(&format!(r#"{{"{member}":1,"{member}":2}}"#));
        crate::redact::begin();
        assert_eq!(
            load_reviewer_acknowledgement(Some(&note)).unwrap_err(),
            "input.csv: review note could not be read (JSON member 'token=[REDACTED credential 1]' appears more than once.)."
        );
    }

    #[test]
    fn acknowledgement_reports_the_json_integer_digit_limit() {
        let comment = "1".repeat(4301);
        let note = snapshot(&format!(
            r#"{{"reviewer_initials":"DR","reviewed_on":"2026-03-31","comment":{comment}}}"#
        ));
        assert_eq!(
            load_reviewer_acknowledgement(Some(&note)).unwrap_err(),
            "input.csv: review note could not be read (Exceeds the limit (4300 digits) for integer string conversion: value has 4301 digits)."
        );
    }

    #[test]
    fn csv_rows_refuses_malformed_header() {
        let err = csv_rows(&snapshot(&"T".repeat(131_073)), &["T"], "Input")
            .err()
            .unwrap();
        assert!(err.contains("Input is not valid CSV:"), "{err}");
    }
}
