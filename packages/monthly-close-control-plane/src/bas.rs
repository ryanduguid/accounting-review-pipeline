// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! A drafted BAS workpaper: labels G1, G2, G3, G10, G11, 1A and 1B from a
//! ledger export placed by a supplied tax-code map, and W1 and W2 from a
//! payroll register, each total naming the rows behind it. It lodges nothing.
use crate::{
    Result,
    decimal::{self, Decimal},
    duplicates, engine,
    isodate::{self, Date},
    loader::{self, SourceSnapshot},
    models::{ExceptionItem, GstClass, GstSettlements, Status, TrialBalanceRow},
    payroll,
    pyjson::{self, Json},
    pytext, reconciliation,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub const COLUMNS: [&str; 9] = [
    "Tenant",
    "LineID",
    "Date",
    "PaidDate",
    "AccountID",
    "TaxCode",
    "Gross",
    "GST",
    "Currency",
];
pub const MAP_COLUMNS: [&str; 3] = ["TaxCode", "AccountID", "Treatment"];
pub const BOUNDARY: &str = "A draft for a reviewer; it lodges nothing and is not a BAS. Each label is the sum of the rows it names, placed by the supplied tax-code map. The map, each row's coding, and anything the labels cannot show (adjustments, instalments, private use, the financial acquisitions threshold) are the reviewer's to confirm.";
pub const HOLD_UNRECONCILED_BANK: &str = "HOLD_UNRECONCILED_BANK";
pub const BANK_HOLD_CONTROL_NOTE: &str = "HOLD_UNRECONCILED_BANK is a conservative firm-level readiness control, not automatically a statutory prohibition on lodging a BAS. Exceptional lodgment decisions remain with the registered practitioner; any practitioner override must be separately evidenced and must not erase the original HOLD_UNRECONCILED_BANK finding.";
/// The review heuristic `review --gst-mapping` applies by default.
const GST_ABSOLUTE_TOLERANCE: &str = "1.00";
const GST_PERCENTAGE_TOLERANCE: &str = "0.01";

/// Where a supplied treatment sends a row.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Treatment {
    TaxableSale,
    ExportSale,
    GstFreeSale,
    InputTaxedSale,
    /// A purchase: capital or not, and how its GST is claimed.
    Purchase(bool, Credit),
    Excluded,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Credit {
    /// GST in the price, claimed at 1B.
    Creditable,
    /// No GST in the price: GST-free, input-taxed or from an unregistered supplier.
    NoGst,
    /// GST in the price but not claimed: private use, non-deductible or for
    /// making input-taxed sales.
    NotCreditable,
}

const TREATMENTS: [(&str, Treatment); 11] = [
    ("taxable_sale", Treatment::TaxableSale),
    ("export_sale", Treatment::ExportSale),
    ("gst_free_sale", Treatment::GstFreeSale),
    ("input_taxed_sale", Treatment::InputTaxedSale),
    (
        "capital_creditable",
        Treatment::Purchase(true, Credit::Creditable),
    ),
    ("capital_no_gst", Treatment::Purchase(true, Credit::NoGst)),
    (
        "capital_not_creditable",
        Treatment::Purchase(true, Credit::NotCreditable),
    ),
    (
        "non_capital_creditable",
        Treatment::Purchase(false, Credit::Creditable),
    ),
    (
        "non_capital_no_gst",
        Treatment::Purchase(false, Credit::NoGst),
    ),
    (
        "non_capital_not_creditable",
        Treatment::Purchase(false, Credit::NotCreditable),
    ),
    ("bas_excluded", Treatment::Excluded),
];

impl Treatment {
    /// The G labels its gross amount goes to.
    fn labels(self) -> &'static [&'static str] {
        match self {
            Self::TaxableSale | Self::InputTaxedSale => &["G1"],
            Self::ExportSale => &["G1", "G2"],
            Self::GstFreeSale => &["G1", "G3"],
            Self::Purchase(true, _) => &["G10"],
            Self::Purchase(false, _) => &["G11"],
            Self::Excluded => &[],
        }
    }

    /// Whether the row's GST is reported, and whether it may carry any.
    fn gst(self) -> (Option<&'static str>, bool) {
        match self {
            Self::TaxableSale => (Some("1A"), true),
            Self::Purchase(_, Credit::Creditable) => (Some("1B"), true),
            Self::Purchase(_, Credit::NotCreditable) => (None, true),
            _ => (None, false),
        }
    }
}

const LABELS: [(&str, &str); 9] = [
    ("G1", "Total sales, including GST"),
    ("G2", "Export sales"),
    ("G3", "Other GST-free sales"),
    ("G10", "Capital purchases, including GST"),
    ("G11", "Non-capital purchases, including GST"),
    ("1A", "GST on sales"),
    ("1B", "GST on purchases"),
    ("W1", "Total salary, wages and other payments"),
    ("W2", "Amounts withheld from payments shown at W1"),
];

struct Line {
    id: String,
    account: String,
    tax_code: String,
    gross: Decimal,
    gst: Decimal,
    /// The date the row falls in a period on the declared basis; None when
    /// unpaid on the cash basis.
    placed: Option<Date>,
}

fn load(source: &SourceSnapshot, currency: &str, cash: bool) -> Result<(String, Vec<Line>)> {
    let path = crate::pypath::text(&source.path);
    let mut tenant = None;
    let mut lines = Vec::new();
    let mut seen = BTreeSet::new();
    for row in loader::csv_rows(source, &COLUMNS, "Ledger")? {
        let row = row?;
        let text = |field| row.text(field, field == "PaidDate");
        let name = text("Tenant")?;
        if *tenant.get_or_insert_with(|| name.clone()) != name {
            return Err("A ledger must belong to one tenant; draft each tenant separately.".into());
        }
        let refuse = |what: String| Err(format!("{path}: row {} {what}", row.number));
        row.check_currency(currency)?;
        let id = text("LineID")?;
        if !seen.insert(id.clone()) {
            return refuse(format!("repeats LineID {}.", pytext::repr(&id)));
        }
        let date = row.date("Date")?;
        let paid = if text("PaidDate")?.is_empty() {
            None
        } else {
            Some(row.date("PaidDate")?)
        };
        let money = |field| reconciliation::money(&text(field)?, field, &source.path, row.number);
        lines.push(Line {
            id,
            account: text("AccountID")?,
            tax_code: text("TaxCode")?,
            gross: money("Gross")?,
            gst: money("GST")?,
            placed: if cash {
                paid
            } else {
                Some(paid.map_or(date, |paid| paid.min(date)))
            },
        });
    }
    match tenant {
        Some(tenant) => Ok((tenant, lines)),
        None => Err(format!("{path}: no ledger rows were supplied.")),
    }
}

/// The map from tax code, and optionally account, to a treatment. A row for
/// one account overrides the tax code's row with a blank `AccountID`.
type TaxCodeMap = BTreeMap<(String, String), (&'static str, Treatment)>;

fn load_map(source: &SourceSnapshot) -> Result<TaxCodeMap> {
    let path = crate::pypath::text(&source.path);
    let mut map = BTreeMap::new();
    for row in loader::csv_rows(source, &MAP_COLUMNS, "Tax-code map")? {
        let row = row?;
        let refuse = |what: String| Err(format!("{path}: row {} {what}", row.number));
        let code = row.text("TaxCode", false)?;
        let account = row.text("AccountID", true)?;
        let named = row.text("Treatment", false)?;
        let Some(&(name, treatment)) = TREATMENTS.iter().find(|(name, _)| *name == named) else {
            return refuse(format!(
                "has Treatment {}, which is not one of {}.",
                pytext::repr(&named),
                TREATMENTS.map(|(name, _)| name).join(", ")
            ));
        };
        if map.insert((code, account), (name, treatment)).is_some() {
            return refuse("repeats a TaxCode and AccountID already mapped.".into());
        }
    }
    if map.is_empty() {
        return Err(format!("{path}: no tax codes were mapped."));
    }
    Ok(map)
}

/// Why a row in the period cannot be placed, if it cannot.
fn unplaceable(line: &Line, treatment: Option<(&str, Treatment)>) -> Option<String> {
    let Some((name, treatment)) = treatment else {
        return Some(format!(
            "the tax-code map has no row for TaxCode {} on AccountID {} or on any account",
            pytext::repr(&line.tax_code),
            pytext::repr(&line.account)
        ));
    };
    let zero = Decimal::zero();
    let sign = |value: &Decimal| value.cmp_value(&zero);
    if !line.gst.is_zero() && !treatment.gst().1 {
        return Some(format!(
            "carries GST of {}, but {name} takes none",
            reconciliation::fixed(&line.gst)
        ));
    }
    if !line.gst.is_zero()
        && (sign(&line.gst) != sign(&line.gross)
            || line.gst.abs().cmp_value(&line.gross.abs()).is_gt())
    {
        return Some(format!(
            "has GST {} that is not part of its Gross {}",
            reconciliation::fixed(&line.gst),
            reconciliation::fixed(&line.gross)
        ));
    }
    None
}

struct Label {
    amount: Decimal,
    rows: Vec<String>,
}

impl Default for Label {
    fn default() -> Self {
        Self {
            amount: Decimal::zero(),
            rows: Vec::new(),
        }
    }
}

impl Label {
    fn add(&mut self, amount: &Decimal, row: String) -> Result<()> {
        self.amount = decimal_total([&self.amount, amount])?;
        self.rows.push(row);
        Ok(())
    }
}

fn decimal_total<'a>(values: impl IntoIterator<Item = &'a Decimal>) -> Result<Decimal> {
    engine::exact_total(values, "Period", "BAS label")
}

/// Draft the BAS workpaper for the period `start` to `end`.
pub struct BasConfig<'a> {
    pub ledger: &'a Path,
    pub source_ledger: Option<&'a Path>,
    pub tax_codes: &'a Path,
    pub payroll: Option<&'a Path>,
    pub bank_reconciliation: Option<&'a Path>,
    pub currency: &'a str,
    pub period_start: &'a str,
    pub period_end: &'a str,
    pub basis: &'a str,
}

pub fn bas_workpaper(config: &BasConfig) -> Result<Json> {
    let (start, end) =
        duplicates::period_options(config.currency, config.period_start, config.period_end)?;
    let cash = match config.basis {
        "cash" => true,
        "accruals" => false,
        _ => return Err("--basis must be accruals or cash.".into()),
    };
    let ledger = SourceSnapshot::capture(config.ledger, "Ledger")?;
    let source_ledger = config
        .source_ledger
        .map(|path| SourceSnapshot::capture(path, "Source ledger"))
        .transpose()?;
    let map = SourceSnapshot::capture(config.tax_codes, "Tax-code map")?;
    let payroll = config
        .payroll
        .map(|path| SourceSnapshot::capture(path, "Payroll register"))
        .transpose()?;
    let bank_reconciliation = config
        .bank_reconciliation
        .map(|path| SourceSnapshot::capture(path, "Bank reconciliation"))
        .transpose()?;
    let sources = Sources {
        ledger: &ledger,
        source_ledger: source_ledger.as_ref(),
        map: &map,
        payroll: payroll.as_ref(),
        bank_reconciliation: bank_reconciliation.as_ref(),
    };
    decimal::with_precision(40, || draft(&sources, config.currency, (start, end), cash))
}

struct Sources<'a> {
    ledger: &'a SourceSnapshot,
    source_ledger: Option<&'a SourceSnapshot>,
    map: &'a SourceSnapshot,
    payroll: Option<&'a SourceSnapshot>,
    bank_reconciliation: Option<&'a SourceSnapshot>,
}

/// The labels one ledger fills, the rows that could not be placed, and the
/// GST-exclusive bases behind 1A and 1B.
#[derive(Default)]
struct Placed {
    labels: BTreeMap<&'static str, Label>,
    unplaced: Vec<Json>,
    excluded: Vec<Json>,
    sales_base: Vec<Decimal>,
    purchases_base: Vec<Decimal>,
    in_period: i64,
    outside: i64,
    unpaid: i64,
}

impl Placed {
    fn status(&self, findings: &[Json]) -> Status {
        if !self.unplaced.is_empty() {
            Status::Blocked
        } else if self.in_period == 0 || !findings.is_empty() {
            Status::Review
        } else {
            Status::Pass
        }
    }

    fn add(&mut self, line: &Line, treatment: Treatment) -> Result<()> {
        if treatment == Treatment::Excluded {
            self.excluded.push(Json::str(&line.id));
        }
        for label in treatment.labels() {
            let entry = self.labels.entry(label).or_default();
            entry.add(&line.gross, line.id.clone())?;
        }
        if let (Some(label), _) = treatment.gst() {
            let entry = self.labels.entry(label).or_default();
            entry.add(&line.gst, line.id.clone())?;
            let base = line.gross.sub(&line.gst).value;
            if label == "1A" {
                self.sales_base.push(base);
            } else {
                self.purchases_base.push(base);
            }
        }
        Ok(())
    }
}

/// The treatment for a row: its tax code on its account, else on any account.
fn treatment_for(map: &TaxCodeMap, line: &Line) -> Option<(&'static str, Treatment)> {
    map.get(&(line.tax_code.clone(), line.account.clone()))
        .or_else(|| map.get(&(line.tax_code.clone(), String::new())))
        .copied()
}

fn unplaced_row(line: &Line, reason: &str) -> Json {
    Json::object([
        ("line_id", Json::str(&line.id)),
        ("account_id", Json::str(&line.account)),
        ("tax_code", Json::str(&line.tax_code)),
        ("gross", Json::str(&reconciliation::fixed(&line.gross))),
        ("gst", Json::str(&reconciliation::fixed(&line.gst))),
        ("reason", Json::str(reason)),
    ])
}

fn place(lines: &[Line], map: &TaxCodeMap, (start, end): (Date, Date)) -> Result<Placed> {
    let mut placed = Placed::default();
    for line in lines {
        let Some(date) = line.placed else {
            placed.unpaid += 1;
            continue;
        };
        if date < start || date > end {
            placed.outside += 1;
            continue;
        }
        placed.in_period += 1;
        let treatment = treatment_for(map, line);
        match (unplaceable(line, treatment), treatment) {
            (None, Some((_, treatment))) => placed.add(line, treatment)?,
            (reason, _) => placed
                .unplaced
                .push(unplaced_row(line, &reason.unwrap_or_default())),
        }
    }
    Ok(placed)
}

/// W1 and W2 from the register's pay lines paid in the period.
fn add_payroll(
    source: &SourceSnapshot,
    tenant: &str,
    (start, end): (Date, Date),
    labels: &mut BTreeMap<&'static str, Label>,
) -> Result<()> {
    let (payroll_tenant, lines) = payroll::load(source)?;
    if payroll_tenant != tenant {
        return Err("The payroll register belongs to another tenant than the ledger.".into());
    }
    for line in lines
        .iter()
        .filter(|line| start <= line.paid && line.paid <= end)
    {
        let row = format!("payroll row {}", line.row);
        labels
            .entry("W1")
            .or_default()
            .add(&line.earnings, row.clone())?;
        labels.entry("W2").or_default().add(&line.withheld, row)?;
    }
    Ok(())
}

/// Each drafted label with the rows behind it; a negative total adds a finding.
fn label_entries(
    labels: &BTreeMap<&str, Label>,
    payroll: bool,
    findings: &mut Vec<Json>,
) -> Vec<Json> {
    let empty = Label::default();
    let mut drafted = Vec::new();
    for (label, description) in LABELS {
        let from_payroll = label.starts_with('W');
        if from_payroll && !payroll {
            continue;
        }
        let entry = labels.get(label).unwrap_or(&empty);
        let amount = reconciliation::fixed(&entry.amount);
        // G1, 1A and 1B take 0 when nil; the others are left blank.
        let blank = entry.amount.is_zero() && !ZERO_WHEN_NIL.contains(&label);
        let whole = (!blank && !entry.amount.cmp_value(&Decimal::zero()).is_lt())
            .then(|| amount.split('.').next().unwrap_or_default().to_owned());
        if whole.is_none() && !blank {
            findings.push(Json::object([
                ("code", Json::str("NEGATIVE_LABEL")),
                ("label", Json::str(label)),
                ("amount", Json::str(&amount)),
                ("reason", Json::str(NEGATIVE_REASON)),
            ]));
        }
        let rows = entry.rows.iter().map(|row| Json::str(row)).collect();
        drafted.push(Json::object([
            ("label", Json::str(label)),
            ("description", Json::str(description)),
            ("amount", Json::str(&amount)),
            (
                "whole_dollars",
                whole.map_or(Json::Null, |text| Json::str(&text)),
            ),
            (
                "source",
                Json::str(if from_payroll { "payroll" } else { "ledger" }),
            ),
            ("blank", Json::Bool(blank)),
            ("rows", Json::Array(rows)),
        ]));
    }
    drafted
}

/// Labels the ATO says take 0 rather than a blank when there is nothing to
/// report.
const ZERO_WHEN_NIL: [&str; 3] = ["G1", "1A", "1B"];

const NEGATIVE_REASON: &str = "The BAS takes no negative figure. Credit notes or refunds larger than the period's own amounts are usually an adjustment, which this draft does not place.";

/// Compare only rows attributable to this period on the requested basis.
fn source_findings(lines: &[Line], source: &[Line], (start, end): (Date, Date)) -> Vec<Json> {
    let in_period = |line: &&Line| {
        line.placed
            .is_some_and(|date| (start..=end).contains(&date))
    };
    let mut expected: BTreeMap<_, _> = source
        .iter()
        .filter(in_period)
        .map(|line| (&line.id, line))
        .collect();
    let mut findings = Vec::new();
    let mut report = |line: &Line, reason: &str| {
        let mut finding = unplaced_row(line, reason);
        finding.set("code", Json::str("BAS_SOURCE_DIFFERENCE"));
        findings.push(finding);
    };
    for line in lines.iter().filter(in_period) {
        let Some(original) = expected.remove(&line.id) else {
            report(line, "No matching source row for this period.");
            continue;
        };
        let mut fields = Vec::new();
        for (field, differs) in [
            ("TaxCode", line.tax_code != original.tax_code),
            ("AccountID", line.account != original.account),
            ("Gross", !line.gross.cmp_value(&original.gross).is_eq()),
            ("GST", !line.gst.cmp_value(&original.gst).is_eq()),
            ("attribution date", line.placed != original.placed),
        ] {
            if differs {
                fields.push(field);
            }
        }
        if !fields.is_empty() {
            report(
                line,
                &format!("Differs from the source row in {}.", fields.join(", ")),
            );
        }
    }
    for line in expected.into_values() {
        report(
            line,
            "Source row missing from the workpaper for this period.",
        );
    }
    findings
}

fn checked_source(
    source: &SourceSnapshot,
    tenant: &str,
    currency: &str,
    cash: bool,
) -> Result<Vec<Line>> {
    let (source_tenant, original) = load(source, currency, cash)?;
    if source_tenant != tenant {
        return Err("The source ledger belongs to another tenant than the ledger.".into());
    }
    Ok(original)
}

fn draft(sources: &Sources, currency: &str, period: (Date, Date), cash: bool) -> Result<Json> {
    let (tenant, lines) = load(sources.ledger, currency, cash)?;
    let map = load_map(sources.map)?;
    let mut placed = place(&lines, &map, period)?;
    let mut digests = vec![
        ("ledger".into(), Json::str(&sources.ledger.sha256)),
        ("tax_codes".into(), Json::str(&sources.map.sha256)),
    ];
    let not_drafted = apply_payroll(sources.payroll, &tenant, period, &mut placed, &mut digests)?;
    let mut findings = reasonableness(&tenant, &placed)?;
    if let Some(source) = sources.source_ledger {
        let original = checked_source(source, &tenant, currency, cash)?;
        digests.push(("source_ledger".into(), Json::str(&source.sha256)));
        findings.extend(source_findings(&lines, &original, period));
    }
    let drafted = label_entries(&placed.labels, sources.payroll.is_some(), &mut findings);
    let bank = evaluate_bank_reconciliation(
        sources.bank_reconciliation,
        &tenant,
        currency,
        period,
        &mut digests,
        &mut findings,
    )?;
    let status = placed.status(&findings);
    let ready_for_lodgment = status == Status::Pass && bank.verified_zero;
    let mut result = duplicates::period_result(false, &tenant, currency, period, BOUNDARY);
    for (key, value) in [
        ("status", Json::str(status.as_str())),
        ("ready_for_lodgment", Json::Bool(ready_for_lodgment)),
        ("basis", Json::str(if cash { "cash" } else { "accruals" })),
        ("amounts_include_gst", Json::Bool(true)),
        ("source_sha256", Json::Object(digests)),
        ("row_count", Json::int(lines.len() as i64)),
        ("rows_in_period", Json::int(placed.in_period)),
        ("rows_outside_period", Json::int(placed.outside)),
        ("rows_unpaid", Json::int(placed.unpaid)),
        ("labels", Json::Array(drafted)),
        ("labels_not_drafted", Json::Array(not_drafted)),
        ("bas_excluded_rows", Json::Array(placed.excluded)),
        ("unplaced", Json::Array(placed.unplaced)),
        ("bank_reconciliation", bank.summary),
        ("findings", Json::Array(findings)),
    ] {
        result.set(key, value);
    }
    Ok(result)
}

fn apply_payroll(
    payroll: Option<&SourceSnapshot>,
    tenant: &str,
    period: (Date, Date),
    placed: &mut Placed,
    digests: &mut Vec<(pyjson::PyStr, Json)>,
) -> Result<Vec<Json>> {
    let mut not_drafted = Vec::new();
    if let Some(source) = payroll {
        add_payroll(source, tenant, period, &mut placed.labels)?;
        digests.push(("payroll".into(), Json::str(&source.sha256)));
    } else {
        for label in ["W1", "W2"] {
            not_drafted.push(Json::object([
                ("label", Json::str(label)),
                ("reason", Json::str("no --payroll register was supplied")),
            ]));
        }
    }
    Ok(not_drafted)
}

struct BankReconOutcome {
    summary: Json,
    verified_zero: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BankReconState {
    Complete,
    Missing,
    Incomplete,
}

struct BankLine {
    row_id: String,
    account_code: String,
    abs_amount: Decimal,
    timing_ref: Option<String>,
}

struct BankReconInput {
    state: BankReconState,
    period: (Date, Date),
    expected: BTreeSet<String>,
    reconciled: BTreeSet<String>,
    lines: Vec<BankLine>,
}

fn bank_str(obj: &Json, key: &str, path: &str) -> Result<String> {
    let value = obj
        .get(key)
        .filter(|v| v.as_pystr().is_some())
        .ok_or_else(|| format!("{path}: bank reconciliation missing string '{key}'."))?;
    let text = loader::json_input_text(value, key, 0, Path::new(path), true)?;
    if text.is_empty() {
        return Err(format!(
            "{path}: bank reconciliation '{key}' must not be blank."
        ));
    }
    Ok(text)
}

fn bank_str_set(obj: &Json, key: &str, path: &str) -> Result<BTreeSet<String>> {
    let arr = obj
        .get(key)
        .and_then(Json::as_array)
        .ok_or_else(|| format!("{path}: bank reconciliation missing array '{key}'."))?;
    let mut set = BTreeSet::new();
    for item in arr {
        let blank = || format!("{path}: '{key}' entries must be non-blank strings.");
        item.as_pystr().ok_or_else(blank)?;
        let text = loader::json_input_text(item, key, 0, Path::new(path), true)?;
        if text.is_empty() {
            return Err(blank());
        }
        set.insert(text);
    }
    Ok(set)
}

fn parse_bank_line(
    item: &Json,
    index: usize,
    path: &Path,
    period: (Date, Date),
    expected: &BTreeSet<String>,
    seen: &mut BTreeSet<String>,
) -> Result<BankLine> {
    let label = crate::pypath::text(path);
    let row_id = bank_str(item, "row_id", &label)?;
    if !seen.insert(row_id.clone()) {
        return Err(format!(
            "{label}: bank reconciliation repeats row_id '{row_id}'."
        ));
    }
    let account_code = bank_str(item, "bank_account", &label)?;
    if !expected.contains(&account_code) {
        return Err(format!(
            "{label}: bank line '{row_id}' references an account not in accounts_expected."
        ));
    }
    let date_raw = bank_str(item, "date", &label)?;
    let date = isodate::date_fromisoformat(&date_raw)
        .ok_or_else(|| format!("{label}: bank line '{row_id}' has invalid date '{date_raw}'."))?;
    if date < period.0 || date > period.1 {
        return Err(format!(
            "{label}: bank line '{row_id}' date '{date_raw}' falls outside the bank reconciliation period."
        ));
    }
    let amount = reconciliation::money(
        &bank_str(item, "amount", &label)?,
        "amount",
        path,
        index + 1,
    )?;
    if amount.is_zero() {
        return Err(format!(
            "{label}: bank line '{row_id}' amount must be non-zero."
        ));
    }
    let class = bank_str(item, "classification", &label)?;
    let timing_ref = match class.as_str() {
        "unreconciled" => None,
        "timing_difference" => Some(bank_str(item, "reference", &label)?),
        _ => {
            return Err(format!(
                "{label}: bank line '{row_id}' classification must be 'unreconciled' or 'timing_difference'."
            ));
        }
    };
    Ok(BankLine {
        row_id,
        account_code,
        abs_amount: amount.abs(),
        timing_ref,
    })
}

fn parse_bank_state(doc: &Json, label: &str) -> Result<BankReconState> {
    match bank_str(doc, "reconciliation_state", label)?.as_str() {
        "complete" => Ok(BankReconState::Complete),
        "missing" => Ok(BankReconState::Missing),
        "incomplete" => Ok(BankReconState::Incomplete),
        other => Err(format!(
            "{label}: reconciliation_state '{other}' must be 'complete', 'missing' or 'incomplete'."
        )),
    }
}

fn parse_bank_reconciliation(
    source: &SourceSnapshot,
    tenant: &str,
    currency: &str,
) -> Result<BankReconInput> {
    let label = crate::pypath::text(&source.path);
    let raw = std::str::from_utf8(&source.content)
        .map_err(|_| format!("{label}: bank reconciliation must be UTF-8 JSON."))?;
    let doc = pyjson::loads(raw)
        .map_err(|e| format!("{label}: invalid bank reconciliation JSON: {e:?}"))?;
    if bank_str(&doc, "tenant", &label)? != tenant {
        return Err("The bank reconciliation belongs to another tenant than the ledger.".into());
    }
    if bank_str(&doc, "currency", &label)? != currency {
        return Err(format!(
            "{label}: bank reconciliation currency must match --currency '{currency}'."
        ));
    }
    let period = duplicates::period_options(
        currency,
        &bank_str(&doc, "period_start", &label)?,
        &bank_str(&doc, "period_end", &label)?,
    )?;
    let state = parse_bank_state(&doc, &label)?;
    let expected = bank_str_set(&doc, "accounts_expected", &label)?;
    let reconciled = bank_str_set(&doc, "accounts_reconciled", &label)?;
    let raw_lines = doc
        .get("unreconciled_lines")
        .and_then(Json::as_array)
        .ok_or_else(|| {
            format!("{label}: bank reconciliation missing array 'unreconciled_lines'.")
        })?;
    validate_bank_consistency(&label, state, &expected, &reconciled, raw_lines.len())?;
    let mut seen = BTreeSet::new();
    let mut lines = Vec::with_capacity(raw_lines.len());
    for (idx, item) in raw_lines.iter().enumerate() {
        lines.push(parse_bank_line(
            item,
            idx,
            &source.path,
            period,
            &expected,
            &mut seen,
        )?);
    }
    Ok(BankReconInput {
        state,
        period,
        expected,
        reconciled,
        lines,
    })
}

fn validate_bank_consistency(
    label: &str,
    state: BankReconState,
    expected: &BTreeSet<String>,
    reconciled: &BTreeSet<String>,
    line_count: usize,
) -> Result<()> {
    if state == BankReconState::Missing && (!reconciled.is_empty() || line_count > 0) {
        return Err(format!(
            "{label}: contradictory bank reconciliation: state 'missing' cannot list reconciled accounts or unreconciled lines."
        ));
    }
    if state == BankReconState::Complete && (expected.is_empty() || reconciled.is_empty()) {
        return Err(format!(
            "{label}: contradictory bank reconciliation: state 'complete' requires non-empty accounts_expected and accounts_reconciled."
        ));
    }
    if !reconciled.is_subset(expected) {
        return Err(format!(
            "{label}: contradictory bank reconciliation: accounts_reconciled contains an account not in accounts_expected."
        ));
    }
    Ok(())
}

fn lines_exposure_json(lines: &[&BankLine]) -> Result<(Json, String)> {
    let total = decimal_total(lines.iter().map(|l| &l.abs_amount))?;
    let formatted = reconciliation::fixed(&total);
    let row_ids: Vec<Json> = lines.iter().map(|l| Json::str(&l.row_id)).collect();
    let accounts: BTreeSet<&str> = lines.iter().map(|l| l.account_code.as_str()).collect();
    let refs: Vec<Json> = lines
        .iter()
        .filter_map(|l| l.timing_ref.as_deref().map(Json::str))
        .collect();
    let mut obj = Json::object([
        ("count", Json::int(lines.len() as i64)),
        ("absolute_exposure", Json::str(&formatted)),
        ("row_ids", Json::Array(row_ids)),
        (
            "affected_bank_accounts",
            Json::Array(accounts.into_iter().map(Json::str).collect()),
        ),
    ]);
    if !refs.is_empty() {
        obj.set("references", Json::Array(refs));
    }
    Ok((obj, formatted))
}

fn push_bank_hold_finding(
    findings: &mut Vec<Json>,
    reason_code: &str,
    reason: String,
    extra: Vec<(&str, Json)>,
) {
    let mut obj = Json::object([
        ("code", Json::str(HOLD_UNRECONCILED_BANK)),
        ("reason_code", Json::str(reason_code)),
        ("reason", Json::str(&reason)),
        ("readiness_control_note", Json::str(BANK_HOLD_CONTROL_NOTE)),
    ]);
    for (k, v) in extra {
        obj.set(k, v);
    }
    findings.push(obj);
}

fn evaluate_bank_reconciliation(
    source: Option<&SourceSnapshot>,
    tenant: &str,
    currency: &str,
    bas_period: (Date, Date),
    digests: &mut Vec<(pyjson::PyStr, Json)>,
    findings: &mut Vec<Json>,
) -> Result<BankReconOutcome> {
    let Some(source) = source else {
        return Ok(BankReconOutcome {
            summary: Json::object([
                ("state", Json::str("missing_not_supplied")),
                ("verified_zero_unreconciled", Json::Bool(false)),
                ("hold_active", Json::Bool(false)),
                (
                    "note",
                    Json::str(
                        "Bank reconciliation export was not supplied; missing information is never interpreted as zero unreconciled transactions. Supply --bank-reconciliation to evaluate HOLD_UNRECONCILED_BANK.",
                    ),
                ),
                ("readiness_control_note", Json::str(BANK_HOLD_CONTROL_NOTE)),
            ]),
            verified_zero: false,
        });
    };
    digests.push(("bank_reconciliation".into(), Json::str(&source.sha256)));
    let input = parse_bank_reconciliation(source, tenant, currency)?;
    build_bank_outcome(&input, bas_period, findings)
}

fn fmt_period(period: (Date, Date)) -> String {
    format!(
        "{:04}-{:02}-{:02}..{:04}-{:02}-{:02}",
        period.0.year, period.0.month, period.0.day, period.1.year, period.1.month, period.1.day
    )
}

fn emit_bank_state_finding(
    input: &BankReconInput,
    is_incomplete: bool,
    missing_accounts: &[Json],
    findings: &mut Vec<Json>,
) {
    if input.state == BankReconState::Missing {
        push_bank_hold_finding(
            findings,
            "missing_bank_reconciliation",
            "Bank reconciliation export is missing; missing information is never interpreted as zero unreconciled transactions.".into(),
            vec![],
        );
    } else if is_incomplete {
        push_bank_hold_finding(
            findings,
            "incomplete_bank_reconciliation",
            "Bank reconciliation evidence is incomplete for the BAS period or expected bank accounts.".into(),
            vec![
                ("missing_bank_accounts", Json::Array(missing_accounts.to_vec())),
                ("period_covered", Json::str(&fmt_period(input.period))),
            ],
        );
    }
}

fn emit_bank_line_findings(
    unrec_count: usize,
    unrec_exp: &str,
    unrec_json: &Json,
    timing_count: usize,
    timing_exp: &str,
    timing_json: &Json,
    findings: &mut Vec<Json>,
) {
    if unrec_count > 0 {
        push_bank_hold_finding(
            findings,
            "unreconciled_bank_lines",
            format!(
                "{unrec_count} unreconciled bank line(s) remain with non-netted absolute exposure of {unrec_exp}."
            ),
            vec![("unreconciled", unrec_json.clone())],
        );
    }
    if timing_count > 0 {
        push_bank_hold_finding(
            findings,
            "documented_timing_differences",
            format!(
                "{timing_count} documented timing difference(s) remain with non-netted absolute exposure of {timing_exp}; surfaced for practitioner review without erasing exposure."
            ),
            vec![("timing_differences", timing_json.clone())],
        );
    }
}

fn bank_state_label(
    state: BankReconState,
    is_incomplete: bool,
    has_unreconciled: bool,
    has_timing: bool,
) -> &'static str {
    if state == BankReconState::Missing {
        "missing"
    } else if is_incomplete {
        "incomplete"
    } else if has_unreconciled {
        "unreconciled_lines"
    } else if has_timing {
        "timing_differences_only"
    } else {
        "complete"
    }
}

fn build_bank_outcome(
    input: &BankReconInput,
    bas_period: (Date, Date),
    findings: &mut Vec<Json>,
) -> Result<BankReconOutcome> {
    let missing_accounts: Vec<Json> = input
        .expected
        .difference(&input.reconciled)
        .map(|a| Json::str(a))
        .collect();
    let partial_period = input.period.0 > bas_period.0 || input.period.1 < bas_period.1;
    let (unreconciled, timing): (Vec<&BankLine>, Vec<&BankLine>) =
        input.lines.iter().partition(|l| l.timing_ref.is_none());
    let (unrec_json, unrec_exp) = lines_exposure_json(&unreconciled)?;
    let (timing_json, timing_exp) = lines_exposure_json(&timing)?;
    let is_incomplete = input.state == BankReconState::Incomplete
        || (input.state == BankReconState::Complete
            && (!missing_accounts.is_empty() || partial_period));
    emit_bank_state_finding(input, is_incomplete, &missing_accounts, findings);
    emit_bank_line_findings(
        unreconciled.len(),
        &unrec_exp,
        &unrec_json,
        timing.len(),
        &timing_exp,
        &timing_json,
        findings,
    );
    let state_label = bank_state_label(
        input.state,
        is_incomplete,
        !unreconciled.is_empty(),
        !timing.is_empty(),
    );
    let verified_zero = state_label == "complete";
    let summary = Json::object([
        ("state", Json::str(state_label)),
        ("verified_zero_unreconciled", Json::Bool(verified_zero)),
        ("hold_active", Json::Bool(!verified_zero)),
        ("missing_bank_accounts", Json::Array(missing_accounts)),
        ("unreconciled", unrec_json),
        ("timing_differences", timing_json),
        ("readiness_control_note", Json::str(BANK_HOLD_CONTROL_NOTE)),
    ]);
    Ok(BankReconOutcome {
        summary,
        verified_zero,
    })
}

/// The 4 trial-balance rows the GST reasonableness control reads: the
/// GST-exclusive taxable sales and creditable purchases, and 1A and 1B as GST
/// collected and GST paid.
fn reasonableness_rows(tenant: &str, placed: &Placed) -> Result<Vec<TrialBalanceRow>> {
    let amount = |label| {
        placed
            .labels
            .get(label)
            .map_or_else(Decimal::zero, |entry: &Label| entry.amount.clone())
    };
    let row = |id: &str, debit: Decimal, credit: Decimal| TrialBalanceRow {
        report_date: Date::new(2000, 1, 1).expect("valid date"),
        tenant: tenant.to_owned(),
        section: String::new(),
        account_id: id.to_owned(),
        account_name: String::new(),
        account_code: String::new(),
        debit,
        credit,
        ytd_debit: Decimal::zero(),
        ytd_credit: Decimal::zero(),
    };
    let zero = Decimal::zero;
    Ok(vec![
        row("sales", zero(), decimal_total(&placed.sales_base)?),
        row("purchases", decimal_total(&placed.purchases_base)?, zero()),
        row("1A", zero(), amount("1A")),
        row("1B", amount("1B"), zero()),
    ])
}

/// 1A and 1B against 1/10 of their GST-exclusive bases, through the GST
/// reasonableness control `review --gst-mapping` runs, with its default
/// review heuristic and each side compared on its own.
fn reasonableness(tenant: &str, placed: &Placed) -> Result<Vec<Json>> {
    let rows = reasonableness_rows(tenant, placed)?;
    let mapping = BTreeMap::from([
        ("sales".to_owned(), GstClass::TaxableSales),
        ("purchases".to_owned(), GstClass::CreditablePurchases),
        ("1A".to_owned(), GstClass::GstCollected),
        ("1B".to_owned(), GstClass::GstPaid),
    ]);
    let none = GstSettlements {
        sided: true,
        rows: Vec::new(),
    };
    let tolerance = |text| Decimal::parse(text).expect("literal decimal");
    engine::gst_reasonableness_exceptions(
        &rows,
        &mapping,
        Ok(&none),
        &tolerance(GST_ABSOLUTE_TOLERANCE),
        &tolerance(GST_PERCENTAGE_TOLERANCE),
    )
    .map(|(items, _)| items.iter().map(reasonableness_finding).collect())
}

fn reasonableness_finding(item: &ExceptionItem) -> Json {
    let (label, base) = if item.reason.starts_with("GST collected") {
        ("1A", "taxable sales")
    } else if item.reason.starts_with("GST paid") {
        ("1B", "creditable purchases")
    } else {
        ("1A less 1B", "taxable sales less creditable purchases")
    };
    let figure = |value: &Option<Decimal>| {
        Json::str(&reconciliation::fixed(
            value.as_ref().expect("set by the control"),
        ))
    };
    Json::object([
        ("code", Json::str("GST_REASONABLENESS")),
        ("label", Json::str(label)),
        ("drafted", figure(&item.current_value)),
        ("expected", figure(&item.prior_value)),
        ("difference", figure(&item.difference)),
        ("tolerance", figure(&item.threshold)),
        (
            "reason",
            Json::str(&format!(
                "{label} differs from 1/10 of the GST-exclusive {base} by more than the review heuristic (1.00 plus 1% of the expected GST), which is not a rounding bound. Check the tax codes and GST amounts on the rows behind it."
            )),
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pyjson;

    const HEADER: &str = "Tenant,LineID,Date,PaidDate,AccountID,TaxCode,Gross,GST,Currency\n";
    const MAP: &str = "TaxCode,AccountID,Treatment\nS,,taxable_sale\nF,,gst_free_sale\nX,,export_sale\nP,,non_capital_creditable\nP,9,capital_creditable\nN,,non_capital_not_creditable\nE,,bas_excluded\n";
    const PAYROLL: &str = "Tenant,EmployeeID,PayDate,Frequency,Scale,Adjusted,Earnings,Withheld,QualifyingEarnings,Super,FundReceived\nT,E1,2026-07-09,WEEKLY,2,N,1333.45,245.00,1333.45,160.01,2026-07-14\nT,E1,2026-10-01,WEEKLY,2,N,1333.45,245.00,1333.45,160.01,2026-10-06\n";
    /// `(line, date, paid date, account, tax code, gross, GST)`.
    type Row<'a> = (
        &'a str,
        &'a str,
        &'a str,
        &'a str,
        &'a str,
        &'a str,
        &'a str,
    );

    fn ledger(rows: &[Row]) -> String {
        let mut text = HEADER.to_owned();
        for (id, date, paid, account, code, gross, gst) in rows {
            text += &format!("T,{id},{date},{paid},{account},{code},{gross},{gst},AUD\n");
        }
        text
    }

    fn run(ledger: &str, map: &str, payroll: Option<&str>, cash: bool) -> Result<Json> {
        run_with_bank(ledger, map, payroll, None, cash)
    }

    fn run_with_bank(
        ledger: &str,
        map: &str,
        payroll: Option<&str>,
        bank: Option<&str>,
        cash: bool,
    ) -> Result<Json> {
        let snapshot =
            |name: &str, text: &str| SourceSnapshot::new(Path::new(name), text.as_bytes().to_vec());
        let (ledger, map) = (snapshot("ledger.csv", ledger), snapshot("map.csv", map));
        let payroll = payroll.map(|text| snapshot("payroll.csv", text));
        let bank_reconciliation = bank.map(|text| snapshot("bank.json", text));
        let sources = Sources {
            ledger: &ledger,
            source_ledger: None,
            map: &map,
            payroll: payroll.as_ref(),
            bank_reconciliation: bank_reconciliation.as_ref(),
        };
        let period = (
            Date::new(2026, 7, 1).unwrap(),
            Date::new(2026, 9, 30).unwrap(),
        );
        decimal::with_precision(40, || draft(&sources, "AUD", period, cash))
    }

    fn text(value: &Json) -> String {
        value.as_pystr().unwrap().to_utf8().unwrap()
    }

    /// Each drafted label as `label amount whole [rows]`.
    fn labels(result: &Json) -> Vec<String> {
        let items = result.at("labels").as_array().unwrap();
        items
            .iter()
            .map(|item| {
                let rows: Vec<_> = item
                    .at("rows")
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(text)
                    .collect();
                format!(
                    "{} {} {} [{}]",
                    text(item.at("label")),
                    text(item.at("amount")),
                    pyjson::canonical(item.at("whole_dollars")),
                    rows.join(" ")
                )
            })
            .collect()
    }

    fn codes(result: &Json, key: &str, field: &str) -> Vec<String> {
        let items = result.at(key).as_array().unwrap();
        items.iter().map(|item| text(item.at(field))).collect()
    }

    const SALE: Row = ("A", "2026-07-03", "", "1", "S", "1100.00", "100.00");
    const BUY: Row = ("B", "2026-07-04", "", "2", "P", "330.00", "30.00");

    #[test]
    fn each_label_names_its_rows_and_a_clean_draft_passes() {
        let rows = [
            SALE,
            BUY,
            ("C", "2026-07-05", "", "9", "P", "2200.55", "200.05"),
            ("D", "2026-07-06", "", "3", "X", "500.00", "0.00"),
            ("F", "2026-07-07", "", "3", "F", "40.00", "0.00"),
            ("G", "2026-07-08", "", "4", "N", "110.00", "10.00"),
            ("H", "2026-07-09", "", "5", "E", "999.00", "0.00"),
        ];
        let result = run(&ledger(&rows), MAP, None, false).unwrap();
        assert!(result.at("status").is_str("PASS"), "{result:?}");
        assert_eq!(
            labels(&result),
            [
                "G1 1640.00 \"1640\" [A D F]",
                "G2 500.00 \"500\" [D]",
                "G3 40.00 \"40\" [F]",
                "G10 2200.55 \"2200\" [C]",
                "G11 440.00 \"440\" [B G]",
                "1A 100.00 \"100\" [A]",
                "1B 230.05 \"230\" [B C]",
            ]
        );
        assert_eq!(pyjson::canonical(result.at("bas_excluded_rows")), "[\"H\"]");
        assert_eq!(codes(&result, "labels_not_drafted", "label"), ["W1", "W2"]);
    }

    #[test]
    fn rows_are_placed_by_the_declared_basis() {
        let rows = [
            ("A", "2026-06-28", "2026-07-02", "1", "S", "110.00", "10.00"),
            ("B", "2026-07-02", "", "1", "S", "220.00", "20.00"),
            ("C", "2026-09-29", "2026-10-02", "1", "S", "330.00", "30.00"),
            ("D", "2026-10-01", "", "1", "S", "440.00", "40.00"),
        ];
        let accruals = run(&ledger(&rows), MAP, None, false).unwrap();
        assert_eq!(labels(&accruals)[0], "G1 550.00 \"550\" [B C]");
        assert_eq!(pyjson::canonical(accruals.at("rows_outside_period")), "2");
        let cash = run(&ledger(&rows), MAP, None, true).unwrap();
        assert_eq!(labels(&cash)[0], "G1 110.00 \"110\" [A]");
        assert_eq!(pyjson::canonical(cash.at("rows_unpaid")), "2");
        assert_eq!(pyjson::canonical(cash.at("rows_outside_period")), "1");
    }

    #[test]
    fn rows_that_cannot_be_placed_block_the_draft() {
        let rows = [
            SALE,
            ("U", "2026-07-03", "", "1", "Z", "10.00", "1.00"),
            ("V", "2026-07-03", "", "1", "F", "10.00", "1.00"),
            ("W", "2026-07-03", "", "1", "S", "10.00", "-1.00"),
            ("Y", "2026-07-03", "", "1", "S", "10.00", "11.00"),
        ];
        let result = run(&ledger(&rows), MAP, None, false).unwrap();
        assert!(result.at("status").is_str("BLOCKED"));
        let reasons = codes(&result, "unplaced", "reason");
        assert_eq!(codes(&result, "unplaced", "line_id"), ["U", "V", "W", "Y"]);
        assert!(reasons[0].contains("no row for TaxCode 'Z'"), "{reasons:?}");
        assert!(
            reasons[1].contains("gst_free_sale takes none"),
            "{reasons:?}"
        );
        assert!(reasons[2].contains("not part of its Gross"), "{reasons:?}");
        assert!(reasons[3].contains("not part of its Gross"), "{reasons:?}");
    }

    #[test]
    fn gst_away_from_one_tenth_of_its_base_needs_review() {
        let rows = [
            ("A", "2026-07-03", "", "1", "S", "1080.00", "80.00"),
            ("B", "2026-07-04", "", "2", "P", "350.00", "50.00"),
        ];
        let result = run(&ledger(&rows), MAP, None, false).unwrap();
        assert!(result.at("status").is_str("REVIEW"));
        assert_eq!(
            codes(&result, "findings", "label"),
            ["1A less 1B", "1A", "1B"]
        );
        let first = &result.at("findings").as_array().unwrap()[1];
        assert_eq!(text(first.at("drafted")), "80.00");
        assert_eq!(text(first.at("expected")), "100.00");
        assert_eq!(text(first.at("tolerance")), "2.00");
    }

    #[test]
    fn a_negative_label_needs_review_and_has_no_whole_dollars() {
        let rows = [("A", "2026-07-03", "", "1", "S", "-110.00", "-10.00")];
        let result = run(&ledger(&rows), MAP, None, false).unwrap();
        assert!(result.at("status").is_str("REVIEW"));
        assert_eq!(labels(&result)[0], "G1 -110.00 null [A]");
        assert_eq!(
            codes(&result, "findings", "code"),
            ["NEGATIVE_LABEL", "NEGATIVE_LABEL"]
        );
    }

    #[test]
    fn a_ledger_with_nothing_in_the_period_needs_review() {
        let rows = [("A", "2026-06-03", "", "1", "S", "110.00", "10.00")];
        let result = run(&ledger(&rows), MAP, None, false).unwrap();
        assert!(result.at("status").is_str("REVIEW"));
        assert!(result.at("findings").as_array().unwrap().is_empty());
    }

    #[test]
    fn a_payroll_register_drafts_w1_and_w2() {
        let result = run(&ledger(&[SALE, BUY]), MAP, Some(PAYROLL), false).unwrap();
        assert!(result.at("status").is_str("PASS"));
        let drafted = labels(&result);
        assert_eq!(drafted[7], "W1 1333.45 \"1333\" [payroll row 2]");
        assert_eq!(drafted[8], "W2 245.00 \"245\" [payroll row 2]");
        assert!(
            result
                .at("labels_not_drafted")
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(result.at("source_sha256").get("payroll").is_some());
        let labels_json = result.at("labels").as_array().unwrap();
        assert!(labels_json[1].at("blank").as_bool().unwrap());
        assert!(!labels_json[0].at("blank").as_bool().unwrap());
        let later = PAYROLL.replace("2026-07-09", "2026-10-08");
        let result = run(&ledger(&[SALE]), MAP, Some(&later), false).unwrap();
        let drafted = labels(&result);
        assert_eq!(drafted[5], "1A 100.00 \"100\" [A]");
        assert_eq!(drafted[6], "1B 0.00 \"0\" []");
        assert_eq!(drafted[7], "W1 0.00 null []");
        assert_eq!(drafted[8], "W2 0.00 null []");
        assert!(result.at("status").is_str("PASS"));
        let other = PAYROLL.replace("\nT,", "\nU,");
        let error = run(&ledger(&[SALE]), MAP, Some(&other), false).unwrap_err();
        assert!(error.contains("another tenant"), "{error}");
    }

    #[test]
    fn malformed_ledgers_and_maps_are_refused() {
        let refused = |ledger: &str, map: &str, message: &str| {
            let error = run(ledger, map, None, false).unwrap_err();
            assert!(error.contains(message), "{error}");
        };
        let one = ledger(&[SALE]);
        refused(HEADER, MAP, "no ledger rows");
        refused(&ledger(&[SALE, SALE]), MAP, "repeats LineID 'A'");
        refused(&one.replace(",AUD\n", ",NZD\n"), MAP, "--currency 'AUD'");
        refused(
            &(one.clone() + "Q,B,2026-07-03,,1,S,1.00,0.00,AUD\n"),
            MAP,
            "one tenant",
        );
        refused(
            &one.replace("1100.00", "1100.001"),
            MAP,
            "two decimal places",
        );
        refused(&one.replace(",1,S,", ",,S,"), MAP, "AccountID");
        refused(&one, "TaxCode,AccountID,Treatment\n", "no tax codes");
        refused(
            &one,
            &(MAP.to_owned() + "S,,gst_free_sale\n"),
            "repeats a TaxCode",
        );
        refused(
            &one,
            "TaxCode,AccountID,Treatment\nS,,taxable\n",
            "'taxable', which is not one of",
        );
    }

    #[test]
    fn options_are_checked_before_reading() {
        let missing = Path::new("absent.csv");
        for (currency, start, basis, message) in [
            ("aud", "2026-07-01", "accruals", "three-letter currency"),
            ("AUD", "2026-10-01", "accruals", "must not follow"),
            (
                "AUD",
                "2026-07-01",
                "payments",
                "--basis must be accruals or cash",
            ),
            ("AUD", "2026-07-01", "cash", "absent.csv"),
        ] {
            let config = BasConfig {
                ledger: missing,
                source_ledger: None,
                tax_codes: missing,
                payroll: Some(missing),
                bank_reconciliation: None,
                currency,
                period_start: start,
                period_end: "2026-09-30",
                basis,
            };
            let error = bas_workpaper(&config).unwrap_err();
            assert!(error.contains(message), "{error}");
        }
    }

    #[test]
    fn bank_hold_covers_omitted_complete_and_non_netting_unreconciled() {
        let clean = ledger(&[SALE, BUY]);
        let omitted = run(&clean, MAP, None, false).unwrap();
        assert!(omitted.at("status").is_str("PASS"));
        assert_eq!(omitted.at("ready_for_lodgment").as_bool(), Some(false));
        assert!(
            omitted
                .at("bank_reconciliation")
                .at("state")
                .is_str("missing_not_supplied")
        );
        assert_eq!(
            omitted
                .at("bank_reconciliation")
                .at("verified_zero_unreconciled")
                .as_bool(),
            Some(false)
        );

        let complete = r#"{"tenant":"T","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":["BANK-01"],"accounts_reconciled":["BANK-01"],"unreconciled_lines":[]}"#;
        let res1 = run_with_bank(&clean, MAP, None, Some(complete), false).unwrap();
        assert!(res1.at("status").is_str("PASS"));
        assert_eq!(res1.at("ready_for_lodgment").as_bool(), Some(true));
        assert!(
            res1.at("bank_reconciliation")
                .at("state")
                .is_str("complete")
        );
        assert!(
            res1.at("source_sha256")
                .get("bank_reconciliation")
                .is_some()
        );

        let offsetting = r#"{"tenant":"T","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":["BANK-01","BANK-02"],"accounts_reconciled":["BANK-01","BANK-02"],"unreconciled_lines":[{"row_id":"BNK-1","bank_account":"BANK-01","date":"2026-08-10","amount":"500.00","classification":"unreconciled"},{"row_id":"BNK-2","bank_account":"BANK-02","date":"2026-08-11","amount":"-500.00","classification":"unreconciled"}]}"#;
        let res2 = run_with_bank(&clean, MAP, None, Some(offsetting), false).unwrap();
        assert!(res2.at("status").is_str("REVIEW"));
        assert_eq!(res2.at("ready_for_lodgment").as_bool(), Some(false));
        assert_eq!(codes(&res2, "findings", "code"), [HOLD_UNRECONCILED_BANK]);
        let unrec = res2.at("bank_reconciliation").at("unreconciled");
        assert_eq!(text(unrec.at("absolute_exposure")), "1000.00");
        assert_eq!(pyjson::canonical(unrec.at("count")), "2");
        assert_eq!(labels(&res2)[0], "G1 1100.00 \"1100\" [A]");
    }

    #[test]
    fn bank_hold_covers_missing_incomplete_and_timing_differences() {
        let clean = ledger(&[SALE, BUY]);
        let missing = r#"{"tenant":"T","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"missing","accounts_expected":["BANK-01"],"accounts_reconciled":[],"unreconciled_lines":[]}"#;
        let res3 = run_with_bank(&clean, MAP, None, Some(missing), false).unwrap();
        assert!(res3.at("status").is_str("REVIEW"));
        assert_eq!(res3.at("ready_for_lodgment").as_bool(), Some(false));
        assert_eq!(
            codes(&res3, "findings", "reason_code"),
            ["missing_bank_reconciliation"]
        );

        let incomplete = r#"{"tenant":"T","currency":"AUD","period_start":"2026-07-01","period_end":"2026-08-31","reconciliation_state":"incomplete","accounts_expected":["BANK-01","BANK-02"],"accounts_reconciled":["BANK-01"],"unreconciled_lines":[]}"#;
        let res4 = run_with_bank(&clean, MAP, None, Some(incomplete), false).unwrap();
        assert!(res4.at("status").is_str("REVIEW"));
        assert_eq!(res4.at("ready_for_lodgment").as_bool(), Some(false));
        assert_eq!(
            codes(&res4, "findings", "reason_code"),
            ["incomplete_bank_reconciliation"]
        );
        assert_eq!(
            pyjson::canonical(res4.at("bank_reconciliation").at("missing_bank_accounts")),
            "[\"BANK-02\"]"
        );

        let timing = r#"{"tenant":"T","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":["BANK-01"],"accounts_reconciled":["BANK-01"],"unreconciled_lines":[{"row_id":"TIM-1","bank_account":"BANK-01","date":"2026-09-30","amount":"-250.00","classification":"timing_difference","reference":"CHQ-1042"}]}"#;
        let res5 = run_with_bank(&clean, MAP, None, Some(timing), false).unwrap();
        assert!(res5.at("status").is_str("REVIEW"));
        assert_eq!(res5.at("ready_for_lodgment").as_bool(), Some(false));
        assert_eq!(
            codes(&res5, "findings", "reason_code"),
            ["documented_timing_differences"]
        );
        assert_eq!(
            text(
                res5.at("bank_reconciliation")
                    .at("timing_differences")
                    .at("absolute_exposure")
            ),
            "250.00"
        );
    }

    #[test]
    fn bank_hold_rejects_malformed_and_contradictory_inputs() {
        let clean = ledger(&[SALE, BUY]);
        for bad in [
            "not json",
            r#"{"tenant":"OTHER","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":["B"],"accounts_reconciled":["B"],"unreconciled_lines":[]}"#,
            r#"{"tenant":"T","currency":"NZD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":["B"],"accounts_reconciled":["B"],"unreconciled_lines":[]}"#,
            r#"{"tenant":"T","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"bogus","accounts_expected":["B"],"accounts_reconciled":["B"],"unreconciled_lines":[]}"#,
            r#"{"tenant":"T","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"missing","accounts_expected":["B"],"accounts_reconciled":["B"],"unreconciled_lines":[]}"#,
            r#"{"tenant":"T","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":[],"accounts_reconciled":[],"unreconciled_lines":[]}"#,
            r#"{"tenant":" ","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":["B"],"accounts_reconciled":["B"],"unreconciled_lines":[]}"#,
            r#"{"tenant":"T","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":[""],"accounts_reconciled":["B"],"unreconciled_lines":[]}"#,
            r#"{"tenant":"T","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":["B"],"accounts_reconciled":["B"],"unreconciled_lines":[{"row_id":"R1","bank_account":"B","date":"2026-08-01","amount":"10.00","classification":"unreconciled"},{"row_id":"R1","bank_account":"B","date":"2026-08-02","amount":"10.00","classification":"unreconciled"}]}"#,
            r#"{"tenant":"T","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":["B"],"accounts_reconciled":["B"],"unreconciled_lines":[{"row_id":"R1","bank_account":"UNKNOWN","date":"2026-08-01","amount":"10.00","classification":"unreconciled"}]}"#,
            r#"{"tenant":"T","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":["B"],"accounts_reconciled":["B"],"unreconciled_lines":[{"row_id":"R1","bank_account":"B","date":"2026-99-99","amount":"10.00","classification":"unreconciled"}]}"#,
            r#"{"tenant":"T","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":["B"],"accounts_reconciled":["B"],"unreconciled_lines":[{"row_id":"R1","bank_account":"B","date":"2026-10-05","amount":"10.00","classification":"unreconciled"}]}"#,
            r#"{"tenant":"T","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":["B"],"accounts_reconciled":["B"],"unreconciled_lines":[{"row_id":"R1","bank_account":"B","date":"2026-08-01","amount":"0.00","classification":"unreconciled"}]}"#,
            r#"{"tenant":"T","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":["B"],"accounts_reconciled":["B"],"unreconciled_lines":[{"row_id":"R1","bank_account":"B","date":"2026-08-01","amount":"10.00","classification":"timing_difference"}]}"#,
            r#"{"tenant":"T","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":["B"],"accounts_reconciled":["B"],"unreconciled_lines":[{"row_id":"R1","bank_account":"B","date":"2026-08-01","amount":"10.00","classification":"other"}]}"#,
            r#"{"tenant":"T","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":["B"],"accounts_reconciled":["B"]}"#,
            r#"{"tenant":"T","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_reconciled":["B"],"unreconciled_lines":[]}"#,
            r#"{"tenant":"T","currency":"AUD","period_start":"2026-10-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":["B"],"accounts_reconciled":["B"],"unreconciled_lines":[]}"#,
            r#"{"tenant":"T","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":["B"],"accounts_reconciled":["B"],"unreconciled_lines":[{"row_id":"R1","bank_account":"B","date":"2026-08-01","amount":"10.005","classification":"unreconciled"}]}"#,
            r#"{"tenant":"T","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":["BANK-01"],"accounts_reconciled":["BANK-01","UNKNOWN"],"unreconciled_lines":[]}"#,
            r#"{"tenant":"T","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"incomplete","accounts_expected":[],"accounts_reconciled":[],"unreconciled_lines":[{"row_id":"R1","bank_account":"BANK-01","date":"2026-08-01","amount":"10.00","classification":"unreconciled"}]}"#,
        ] {
            assert!(
                run_with_bank(&clean, MAP, None, Some(bad), false).is_err(),
                "should reject: {bad}"
            );
        }
        let bad_utf8 = SourceSnapshot::new(Path::new("bank.json"), vec![0xff, 0xfe]);
        let (l, m) = (
            SourceSnapshot::new(Path::new("l.csv"), clean.as_bytes().to_vec()),
            SourceSnapshot::new(Path::new("m.csv"), MAP.as_bytes().to_vec()),
        );
        let sources = Sources {
            ledger: &l,
            source_ledger: None,
            map: &m,
            payroll: None,
            bank_reconciliation: Some(&bad_utf8),
        };
        let period = (
            Date::new(2026, 7, 1).unwrap(),
            Date::new(2026, 9, 30).unwrap(),
        );
        assert!(decimal::with_precision(40, || draft(&sources, "AUD", period, false)).is_err());
    }

    #[test]
    fn bank_reconciliation_text_is_read_as_other_inputs_are() {
        let read = |row_id: &str, reference: &str| {
            let bank = format!(
                r#"{{"tenant":"T","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":["B"],"accounts_reconciled":["B"],"unreconciled_lines":[{{"row_id":"{row_id}","bank_account":"B","date":"2026-08-01","amount":"1.00","classification":"timing_difference","reference":"{reference}"}}]}}"#
            );
            run_with_bank(&ledger(&[SALE, BUY]), MAP, None, Some(&bank), false)
        };
        let result = read("R1", "portal password: Wombat77plum").unwrap();
        let result = pyjson::dumps(&result, false);
        assert!(!result.contains("Wombat77plum"), "{result}");
        assert!(result.contains("portal password: [REDACTED credential 1]"));
        assert_eq!(
            read("R\\u001b[2J", "CHQ-1042").unwrap_err(),
            "bank.json: row 0 row_id contains a control or formatting character."
        );
    }
}
