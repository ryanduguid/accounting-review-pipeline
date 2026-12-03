// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Review explicitly mapped schedules without posting or approving accounting.
use crate::{
    Result,
    decimal::{self, Decimal, Outcome},
    isodate::{self, Date},
    loader::SourceSnapshot,
    pyjson::{self, Json, LoadError, PyStr},
    pytext,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub(crate) fn object<'a>(value: &'a Json, fields: &str, label: &str) -> Result<&'a Json> {
    if !value.has_exact_keys(&fields.split_whitespace().collect::<Vec<_>>()) {
        return Err(format!("{label}: expected exactly {fields}."));
    }
    Ok(value)
}
pub(crate) fn text(value: &Json, label: &str) -> Result<PyStr> {
    let error = || format!("{label}: expected non-blank text without outer spaces or controls.");
    let raw = value.as_pystr().ok_or_else(error)?;
    if raw.0.is_empty()
        || raw.0.iter().any(|&cp| cp < 32)
        || raw.0.first().is_some_and(|&cp| pytext::is_space(cp))
        || raw.0.last().is_some_and(|&cp| pytext::is_space(cp))
    {
        return Err(error());
    }
    Ok(raw.clone())
}

/// `value` with each string passed through the redactor, so nothing a
/// schedule review echoes or reports holds a credential. An identifier in a
/// member that joins rows (`field`, its name) stays as written, as in an
/// export's identifier columns.
fn redacted(value: Json, field: &str) -> Json {
    match value {
        Json::Str(raw) => Json::Str(
            if crate::redact::joins(field) && crate::redact::identifier(&raw.os_text()) {
                raw
            } else {
                raw.redacted()
            },
        ),
        Json::Array(items) => Json::Array(
            items
                .into_iter()
                .map(|item| redacted(item, field))
                .collect(),
        ),
        Json::Object(members) => Json::Object(
            members
                .into_iter()
                .map(|(key, value)| {
                    let name = key.os_text();
                    (key, redacted(value, &name))
                })
                .collect(),
        ),
        other => other,
    }
}
fn id(row: &Json, key: &str) -> PyStr {
    row.at(key).as_pystr().unwrap().clone()
}
pub(crate) fn money(value: &Json, label: &str) -> Result<Decimal> {
    let error = || format!("{label}: expected a signed decimal string with at most 2 places.");
    let raw = value.as_pystr().ok_or_else(error)?;
    let points = raw.0.strip_prefix(&[45]).unwrap_or(&raw.0);
    let mut parts = points.split(|&cp| cp == 46);
    let whole = parts.next().unwrap();
    let fraction = parts.next();
    if !(1..=16).contains(&whole.len())
        || whole.iter().any(|&cp| pytext::decimal_value(cp).is_none())
        || fraction.is_some_and(|s| {
            !(1..=2).contains(&s.len()) || s.iter().any(|&cp| pytext::decimal_value(cp).is_none())
        })
        || parts.next().is_some()
    {
        return Err(error());
    }
    Decimal::parse(&raw.to_utf8().unwrap()).map_err(|_| error())
}
pub(crate) fn date(value: &Json, label: &str) -> Result<Date> {
    value
        .as_pystr()
        .and_then(PyStr::to_utf8)
        .and_then(|s| isodate::date_fromisoformat(&s))
        .ok_or_else(|| format!("{label}: expected YYYY-MM-DD."))
}
pub(crate) fn rows<'a>(
    value: &'a Json,
    fields: &str,
    key: &str,
    label: &str,
) -> Result<&'a [Json]> {
    let rows = value
        .as_array()
        .ok_or_else(|| format!("{label}: expected an array."))?;
    let mut seen = BTreeSet::new();
    for row in rows {
        object(row, fields, label)?;
        let identifier = text(row.at(key), &format!("{label}.{key}"))?;
        if !seen.insert(identifier.clone()) {
            return Err(format!(
                "{label}: duplicate {key} {}.",
                identifier.os_text()
            ));
        }
    }
    Ok(rows)
}
pub(crate) fn exact(outcome: Outcome) -> Result<Decimal> {
    if outcome.inexact {
        return Err("[<class 'decimal.Inexact'>]".into());
    }
    if !outcome.value.is_finite() {
        return Err("[<class 'decimal.InvalidOperation'>]".into());
    }
    Ok(outcome.value)
}
fn sum(values: impl IntoIterator<Item = Decimal>) -> Result<Decimal> {
    values
        .into_iter()
        .try_fold(Decimal::zero(), |a, b| exact(a.add(&b)))
}
pub(crate) fn add<K: Ord>(
    values: &mut BTreeMap<K, Decimal>,
    key: K,
    amount: &Decimal,
) -> Result<()> {
    let total = values.entry(key).or_insert_with(Decimal::zero);
    *total = exact(total.add(amount))?;
    Ok(())
}
pub(crate) fn number(value: &Decimal) -> Json {
    Json::str(&value.to_sci_string())
}
pub(crate) fn finding(code: &str, key: &PyStr) -> Json {
    Json::object([("code", Json::str(code)), ("id", Json::Str(key.clone()))])
}
fn joined(values: &[PyStr], separator: &str) -> PyStr {
    let mut points = Vec::new();
    for (index, value) in values.iter().enumerate() {
        if index != 0 {
            points.extend(separator.chars().map(u32::from));
        }
        points.extend(&value.0);
    }
    PyStr(points)
}

/// The schedule kinds, in the order the help lists them.
pub const KINDS: [&str; 5] = [
    "expenses",
    "migration",
    "interentity",
    "prepayments",
    "rollforward",
];

pub fn review_schedule(path: &Path, kind: &str) -> Result<Json> {
    review_snapshot(&SourceSnapshot::capture(path, "schedule")?, kind)
}
pub(crate) type ScheduleFields = Vec<(&'static str, Json)>;

#[expect(
    clippy::too_many_lines,
    reason = "parses and reviews one schedule snapshot"
)]
pub fn review_snapshot(snapshot: &SourceSnapshot, kind: &str) -> Result<Json> {
    let parse = || -> Result<Json> {
        let raw = snapshot.text("schedule")?;
        pyjson::loads_detailed(raw).map_err(|(error, diagnostic)| match error {
            LoadError::Invalid => diagnostic.unwrap(),
            LoadError::DuplicateKey(key) => format!(
                "Duplicate JSON field: {}.",
                crate::redact::credentials(&key.os_text())
            ),
            LoadError::Crash(reason) => reason,
        })
    };
    let data = redacted(
        parse().map_err(|e| format!("Invalid schedule JSON: {e}."))?,
        "",
    );
    if !KINDS.contains(&kind) {
        return Err("Unknown schedule kind.".into());
    }
    if data.get("schema_version").and_then(Json::as_plain_int) != Json::int(1).as_plain_int() {
        return Err("schema_version must be integer 1.".into());
    }
    let currency = data
        .get("currency")
        .and_then(Json::as_pystr)
        .filter(|s| s.0.len() == 3 && s.0.iter().all(|&cp| (65..=90).contains(&cp)))
        .ok_or("currency must be an explicit 3-letter code.")?;
    let cutoff = date(data.get("cutoff").unwrap_or(&Json::Null), "cutoff")?;
    let result = decimal::with_precision(80, || match kind {
        "expenses" => expenses(&data, cutoff),
        "migration" => migration(&data),
        "prepayments" => crate::prepayments::review(&data, cutoff),
        "rollforward" => crate::rollforward::review(&data, cutoff),
        _ => interentity(&data, cutoff),
    })?;
    let findings = result
        .iter()
        .find(|(key, _)| *key == "findings")
        .and_then(|(_, value)| value.as_array())
        .expect("schedule returns a findings array");
    let header = [
        ("schema_version", Json::int(1)),
        ("kind", Json::str(kind)),
        ("currency", Json::Str(currency.clone())),
        ("cutoff", data.at("cutoff").clone()),
        ("source_sha256", Json::str(&snapshot.sha256)),
        (
            "status",
            Json::str(if findings.is_empty() {
                "PASS"
            } else {
                "REVIEW"
            }),
        ),
        (
            "scope",
            Json::str("Supplied records and explicit mappings only; no posting or approval."),
        ),
    ];
    Ok(Json::Object(
        header
            .into_iter()
            .chain(result)
            .map(|(key, value)| (PyStr::from(key), value))
            .collect(),
    ))
}

#[expect(
    clippy::too_many_lines,
    reason = "validates the expenses schedule in order"
)]
fn expenses(data: &Json, cutoff: Date) -> Result<ScheduleFields> {
    object(
        data,
        "schema_version tenant currency cutoff invoices claims payments ledger_balance",
        "expenses",
    )?;
    let tenant = text(data.at("tenant"), "tenant")?;
    let invoices = rows(
        data.at("invoices"),
        "invoice_id supplier reference amount evidence",
        "invoice_id",
        "invoices",
    )?;
    if invoices.is_empty() {
        return Err(
            "Supply the invoice population; empty evidence cannot establish completeness.".into(),
        );
    }
    let claims = rows(
        data.at("claims"),
        "claim_id invoice_id employee amount approved",
        "claim_id",
        "claims",
    )?;
    let payments = rows(
        data.at("payments"),
        "payment_id claim_id amount date reference",
        "payment_id",
        "payments",
    )?;
    let mut findings = Vec::new();
    let mut amounts = BTreeMap::new();
    let mut allocated = BTreeMap::new();
    let mut paid = BTreeMap::new();
    let mut references: BTreeMap<(PyStr, PyStr), Vec<PyStr>> = BTreeMap::new();
    let mut reference_order = Vec::new();
    for row in invoices {
        let amount = money(row.at("amount"), "invoice amount")?;
        if amount <= Decimal::zero() {
            return Err("Invoice amount must be positive.".into());
        }
        let identifier = id(row, "invoice_id");
        amounts.insert(identifier.clone(), amount);
        let reference = (
            text(row.at("supplier"), "supplier")?,
            text(row.at("reference"), "reference")?,
        );
        if !references.contains_key(&reference) {
            reference_order.push(reference.clone());
        }
        references
            .entry(reference)
            .or_default()
            .push(identifier.clone());
        let evidence = row
            .at("evidence")
            .as_pystr()
            .ok_or("evidence must be text; use an empty string for missing evidence.")?;
        if evidence.0.iter().all(|&cp| pytext::is_space(cp)) {
            findings.push(finding("MISSING_RECEIPT", &identifier));
        }
    }
    for key in reference_order {
        let identifiers = &references[&key];
        if identifiers.len() > 1 {
            findings.push(finding(
                "DUPLICATE_INVOICE_REFERENCE",
                &joined(identifiers, ", "),
            ));
        }
    }
    let mut claim_amounts = Vec::with_capacity(claims.len());
    for row in claims {
        text(row.at("employee"), "employee")?;
        let invoice = text(row.at("invoice_id"), "invoice_id")?;
        let amount = money(row.at("amount"), "claim amount")?;
        if amount <= Decimal::zero() || row.at("approved").as_bool().is_none() {
            return Err("Claims require a positive amount and boolean approved.".into());
        }
        add(&mut allocated, invoice.clone(), &amount)?;
        claim_amounts.push(amount);
        if !amounts.contains_key(&invoice) {
            findings.push(finding("UNKNOWN_INVOICE", &id(row, "claim_id")));
        }
        if row.at("approved").as_bool() == Some(false) {
            findings.push(finding("UNAPPROVED_CLAIM", &id(row, "claim_id")));
        }
    }
    for row in invoices {
        let identifier = id(row, "invoice_id");
        let allocation = allocated
            .entry(identifier.clone())
            .or_insert_with(Decimal::zero);
        let difference = exact(amounts[&identifier].sub(allocation))?;
        if !difference.is_zero() {
            let mut item = finding(
                if difference < Decimal::zero() {
                    "OVER_ALLOCATED"
                } else {
                    "UNALLOCATED_INVOICE"
                },
                &identifier,
            );
            item.set("difference", number(&difference));
            findings.push(item);
        }
    }
    let claim_ids: BTreeSet<_> = claims.iter().map(|r| id(r, "claim_id")).collect();
    for row in payments {
        let claim = text(row.at("claim_id"), "payment claim_id")?;
        text(row.at("reference"), "payment reference")?;
        let amount = money(row.at("amount"), "payment amount")?;
        if amount <= Decimal::zero() || date(row.at("date"), "payment date")? > cutoff {
            return Err("Payments require a positive amount and date on or before cutoff.".into());
        }
        add(&mut paid, claim.clone(), &amount)?;
        if !claim_ids.contains(&claim) {
            let mut item = finding("UNLINKED_PAYMENT", &id(row, "payment_id"));
            item.set("amount", number(&amount));
            findings.push(item);
        }
    }
    let mut workpaper = Vec::with_capacity(claims.len());
    for (row, amount) in claims.iter().zip(&claim_amounts) {
        let identifier = id(row, "claim_id");
        let payment = paid.entry(identifier.clone()).or_insert_with(Decimal::zero);
        let remaining = exact(amount.sub(payment))?;
        let mut item = row.clone();
        item.set("paid", number(payment));
        item.set("remaining", number(&remaining));
        workpaper.push(item);
        if remaining < Decimal::zero()
            || (remaining > Decimal::zero() && row.at("approved").as_bool() == Some(true))
        {
            let mut item = finding(
                if remaining < Decimal::zero() {
                    "OVERPAID"
                } else {
                    "UNPAID_APPROVED"
                },
                &identifier,
            );
            item.set("amount", number(&remaining));
            findings.push(item);
        }
    }
    let expected = exact(sum(claim_amounts)?.sub(&sum(paid.values().cloned())?))?;
    let difference = exact(money(data.at("ledger_balance"), "ledger_balance")?.sub(&expected))?;
    if !difference.is_zero() {
        let mut item = finding("CLEARING_DIFFERENCE", &tenant);
        item.set("difference", number(&difference));
        findings.push(item);
    }
    Ok(vec![
        ("tenant", Json::Str(tenant)),
        ("claims", Json::Array(workpaper)),
        ("payments", Json::Array(payments.to_vec())),
        ("invoices", Json::Array(invoices.to_vec())),
        ("expected_ledger_balance", number(&expected)),
        ("ledger_balance", data.at("ledger_balance").clone()),
        ("ledger_difference", number(&difference)),
        ("findings", Json::Array(findings)),
    ])
}

type MigrationKey = (PyStr, PyStr, PyStr, PyStr);
#[expect(
    clippy::too_many_lines,
    reason = "validates the migration schedule in order"
)]
fn migration(data: &Json) -> Result<ScheduleFields> {
    object(
        data,
        "schema_version tenant currency cutoff mapping before after",
        "migration",
    )?;
    let tenant = text(data.at("tenant"), "tenant")?;
    let mappings = rows(
        data.at("mapping"),
        "mapping_id source_account target_account weight",
        "mapping_id",
        "mapping",
    )?;
    let before = rows(
        data.at("before"),
        "row_id item_id account amount reference tax_code",
        "row_id",
        "before",
    )?;
    let after = rows(
        data.at("after"),
        "row_id item_id account amount reference tax_code",
        "row_id",
        "after",
    )?;
    if before.is_empty() {
        return Err("Supply the pre-migration population.".into());
    }
    let mut weights: BTreeMap<PyStr, Vec<(PyStr, Decimal)>> = BTreeMap::new();
    let mut pairs = BTreeSet::new();
    for row in mappings {
        let source = text(row.at("source_account"), "source_account")?;
        let target = text(row.at("target_account"), "target_account")?;
        let valid = row.at("weight").as_pystr().is_some_and(|s| {
            let p = &s.0;
            if p == &[48] || p == &[49] {
                return true;
            }
            if !(3..=8).contains(&p.len()) || p[1] != 46 {
                return false;
            }
            (p[0] == 48 && p[2..].iter().all(|&cp| pytext::decimal_value(cp).is_some()))
                || (p[0] == 49 && p[2..].iter().all(|&cp| cp == 48))
        });
        if !valid {
            return Err("Mapping weight must be a decimal string in (0, 1].".into());
        }
        let weight =
            Decimal::parse(&row.at("weight").as_pystr().unwrap().to_utf8().unwrap()).unwrap();
        if weight <= Decimal::zero() || !pairs.insert((source.clone(), target.clone())) {
            return Err("Mapping weights must be positive and source/target pairs unique.".into());
        }
        weights.entry(source).or_default().push((target, weight));
    }
    for rows in weights.values() {
        if sum(rows.iter().map(|(_, w)| w.clone()))? != Decimal::parse("1").unwrap() {
            return Err("Each source account's mapping weights must sum to 1.".into());
        }
    }
    let unit_weight = Decimal::parse("1").unwrap();
    let mut expected: BTreeMap<MigrationKey, Decimal> = BTreeMap::new();
    let mut actual = BTreeMap::new();
    let mut findings = Vec::new();
    for (rows, values, source_side) in [(before, &mut expected, true), (after, &mut actual, false)]
    {
        let mut seen = BTreeSet::new();
        for row in rows {
            for key in ["item_id", "account", "reference", "tax_code"] {
                text(row.at(key), key)?;
            }
            let amount = money(row.at("amount"), "amount")?;
            let account = id(row, "account");
            if !seen.insert((id(row, "item_id"), account.clone())) {
                let mut item = finding("DUPLICATE_ITEM", &id(row, "row_id"));
                item.set(
                    "side",
                    Json::str(if source_side { "before" } else { "after" }),
                );
                findings.push(item);
            }
            let mappings = if source_side {
                weights.get(&account).map(Vec::as_slice).unwrap_or_default()
            } else {
                &[]
            };
            if source_side && mappings.is_empty() {
                findings.push(finding("UNMAPPED_ACCOUNT", &account));
            }
            let destinations = mappings
                .iter()
                .map(|(target, weight)| (target, weight))
                .chain((!source_side).then_some((&account, &unit_weight)));
            for (account, weight) in destinations {
                let added = add(
                    values,
                    (
                        id(row, "item_id"),
                        account.clone(),
                        id(row, "reference"),
                        id(row, "tax_code"),
                    ),
                    &exact(amount.mul_outcome(weight))?,
                );
                added?;
            }
        }
    }
    let keys: BTreeSet<_> = expected.keys().chain(actual.keys()).collect();
    let mut differences = Vec::new();
    for key in keys {
        let old = expected.get(key).cloned().unwrap_or_else(Decimal::zero);
        let new = actual.get(key).cloned().unwrap_or_else(Decimal::zero);
        let difference = exact(new.sub(&old))?;
        if !expected.contains_key(key) || !actual.contains_key(key) || !difference.is_zero() {
            differences.push(Json::object([
                ("item_id", Json::Str(key.0.clone())),
                ("account", Json::Str(key.1.clone())),
                ("reference", Json::Str(key.2.clone())),
                ("tax_code", Json::Str(key.3.clone())),
                ("expected", number(&old)),
                ("actual", number(&new)),
                ("difference", number(&difference)),
                (
                    "presence",
                    Json::str(if expected.contains_key(key) && actual.contains_key(key) {
                        "both"
                    } else if expected.contains_key(key) {
                        "before"
                    } else {
                        "after"
                    }),
                ),
            ]));
        }
    }
    if !differences.is_empty() {
        findings.push(finding(
            "ITEM_DIFFERENCES",
            &PyStr::from(differences.len().to_string().as_str()),
        ));
    }
    Ok(vec![
        ("tenant", Json::Str(tenant)),
        ("mapping", Json::Array(mappings.to_vec())),
        ("differences", Json::Array(differences)),
        (
            "before_total",
            number(&sum(before.iter().map(|r| {
                money(r.at("amount"), "amount").expect("each before amount was read above")
            }))?),
        ),
        ("after_total", number(&sum(actual.values().cloned())?)),
        ("findings", Json::Array(findings)),
        (
            "policy",
            Json::str(
                "Item IDs, references and tax codes must be preserved exactly. Weights allocate amounts without rounding.",
            ),
        ),
    ])
}

#[expect(
    clippy::too_many_lines,
    reason = "validates the interentity schedule in order"
)]
fn interentity(data: &Json, cutoff: Date) -> Result<ScheduleFields> {
    object(
        data,
        "schema_version currency cutoff entities records",
        "interentity",
    )?;
    let entities = data
        .at("entities")
        .as_array()
        .filter(|s| s.len() >= 2)
        .ok_or("Supply at least 2 explicit entity IDs.")?
        .iter()
        .map(|v| text(v, "entity"))
        .collect::<Result<Vec<_>>>()?;
    if entities.iter().collect::<BTreeSet<_>>().len() != entities.len() {
        return Err("Entity IDs must be unique.".into());
    }
    let records = rows(
        data.at("records"),
        "row_id entity counterparty account reference date amount disputed evidence",
        "row_id",
        "records",
    )?;
    if records.is_empty() {
        return Err(
            "Supply both entities' records; empty evidence cannot establish agreement.".into(),
        );
    }
    type Group = (Vec<Json>, Vec<Json>);
    let mut groups: BTreeMap<(PyStr, PyStr, PyStr), Group> = BTreeMap::new();
    let mut findings = Vec::new();
    for row in records {
        for key in ["entity", "counterparty", "account", "reference", "evidence"] {
            text(row.at(key), key)?;
        }
        let entity = id(row, "entity");
        let counterparty = id(row, "counterparty");
        if !entities.contains(&entity)
            || !entities.contains(&counterparty)
            || entity == counterparty
        {
            return Err("Each record requires 2 distinct declared entity IDs.".into());
        }
        money(row.at("amount"), "amount")?;
        if date(row.at("date"), "date")? > cutoff || row.at("disputed").as_bool().is_none() {
            return Err("Records require a date on or before cutoff and boolean disputed.".into());
        }
        let (left, right) = if entity < counterparty {
            (entity.clone(), counterparty)
        } else {
            (counterparty, entity.clone())
        };
        let group = groups
            .entry((left.clone(), right, id(row, "reference")))
            .or_default();
        if entity == left {
            group.0.push(row.clone());
        } else {
            group.1.push(row.clone());
        }
        if row.at("disputed").as_bool() == Some(true) {
            findings.push(finding("DISPUTED", &id(row, "row_id")));
        }
    }
    let mut workpaper = Vec::new();
    for ((left, right, reference), (left_rows, right_rows)) in groups {
        let amount =
            |r: &Json| money(r.at("amount"), "amount").expect("each record amount was read above");
        let a = sum(left_rows.iter().map(amount))?;
        let b = sum(right_rows.iter().map(amount))?;
        let difference = exact(a.add(&b))?;
        let status = if left_rows.is_empty() || right_rows.is_empty() {
            "UNMATCHED"
        } else if !difference.is_zero() {
            "DIFFERENCE"
        } else {
            "AGREES"
        };
        if status != "AGREES" {
            let mut item = finding(
                status,
                &joined(&[left.clone(), right.clone(), reference.clone()], "/"),
            );
            item.set("difference", number(&difference));
            findings.push(item);
        }
        workpaper.push(Json::object([
            ("entity", Json::Str(left.clone())),
            ("counterparty", Json::Str(right.clone())),
            ("reference", Json::Str(reference)),
            ("entity_balance", number(&a)),
            ("counterparty_balance", number(&b)),
            ("difference", number(&difference)),
            ("status", Json::str(status)),
            (
                "records",
                Json::Object(vec![
                    (left, Json::Array(left_rows)),
                    (right, Json::Array(right_rows)),
                ]),
            ),
        ]));
    }
    Ok(vec![
        (
            "entities",
            Json::Array(entities.into_iter().map(Json::Str).collect()),
        ),
        ("pairs", Json::Array(workpaper)),
        ("findings", Json::Array(findings)),
        (
            "policy",
            Json::str(
                "Debit-positive balances; exact reference matching only. No inferred identities or elimination entries.",
            ),
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_schedule_arithmetic_refuses_non_finite_results() {
        let invalid = Outcome {
            value: Decimal::parse("Infinity").unwrap(),
            inexact: false,
        };
        assert_eq!(
            exact(invalid).unwrap_err(),
            "[<class 'decimal.InvalidOperation'>]"
        );
    }

    #[test]
    fn money_accepts_unicode_digits_and_refuses_unbounded_or_fractional_inputs() {
        assert_eq!(
            money(&Json::str("-１２.３４"), "amount")
                .unwrap()
                .to_sci_string(),
            "-12.34"
        );
        for value in ["12345678901234567", "1.001", "+1", "1e2", "-", ".1", "1."] {
            assert!(money(&Json::str(value), "amount").is_err());
        }
    }
    #[test]
    fn snapshot_provenance_binds_exact_bytes_and_schema_failures_precede_calculations() {
        let raw = br#"{"schema_version":true,"currency":"AUD","cutoff":"2026-09-30"}"#;
        let source = SourceSnapshot::new(Path::new("schedule.json"), raw.to_vec());
        assert_eq!(
            review_snapshot(&source, "expenses").unwrap_err(),
            "schema_version must be integer 1."
        );
        assert_eq!(
            review_snapshot(&source, "unknown").unwrap_err(),
            "Unknown schedule kind."
        );
        let bad = SourceSnapshot::new(Path::new("schedule.json"), b"{".to_vec());
        assert!(
            review_snapshot(&bad, "unknown")
                .unwrap_err()
                .starts_with("Invalid schedule JSON:")
        );
    }

    #[test]
    fn schedules_refuse_missing_kind_specific_fields() {
        let raw = br#"{"schema_version":1,"currency":"AUD","cutoff":"2026-09-30"}"#;
        let source = SourceSnapshot::new(Path::new("schedule.json"), raw.to_vec());
        for (kind, expected) in [
            (
                "expenses",
                "expenses: expected exactly schema_version tenant currency cutoff invoices claims payments ledger_balance.",
            ),
            (
                "migration",
                "migration: expected exactly schema_version tenant currency cutoff mapping before after.",
            ),
            (
                "interentity",
                "interentity: expected exactly schema_version currency cutoff entities records.",
            ),
        ] {
            assert_eq!(review_snapshot(&source, kind).unwrap_err(), expected);
        }
    }

    #[test]
    fn expenses_keep_claim_totals_when_a_payment_lands_on_the_cutoff() {
        let mut schedule =
            pyjson::loads(include_str!("../examples/schedules/expenses.json")).unwrap();
        let mut payments = schedule.at("payments").as_array().unwrap().to_vec();
        payments[1].set("date", Json::str("2026-09-30"));
        schedule.set("payments", Json::Array(payments.clone()));
        let run = |schedule: &Json| {
            let source = SourceSnapshot::new(
                Path::new("schedule.json"),
                pyjson::canonical(schedule).into_bytes(),
            );
            review_snapshot(&source, "expenses")
        };
        let report = run(&schedule).unwrap();
        let claim = &report.at("claims").as_array().unwrap()[0];
        let findings = report.at("findings").as_array().unwrap();
        assert!(report.at("status").is_str("REVIEW"));
        assert!(claim.at("paid").is_str("120.00"));
        assert!(claim.at("remaining").is_str("-20.00"));
        assert!(report.at("expected_ledger_balance").is_str("-20.00"));
        assert!(report.at("ledger_difference").is_str("0.00"));
        assert_eq!(findings.len(), 1);
        assert!(findings[0].at("code").is_str("OVERPAID"));
        assert!(findings[0].at("id").is_str("C1"));
        payments[1].set("date", Json::str("2026-10-01"));
        schedule.set("payments", Json::Array(payments));
        assert_eq!(
            run(&schedule).unwrap_err(),
            "Payments require a positive amount and date on or before cutoff."
        );
    }

    #[test]
    fn schedule_totals_keep_the_exact_amount_when_the_next_addition_rounds() {
        decimal::with_precision(28, || {
            let original = "9999999999999999999999999999";
            let mut totals = BTreeMap::new();
            add(&mut totals, "account", &Decimal::parse(original).unwrap()).unwrap();
            assert_eq!(
                add(&mut totals, "account", &Decimal::parse("0.1").unwrap()).unwrap_err(),
                "[<class 'decimal.Inexact'>]"
            );
            assert_eq!(totals["account"].to_sci_string(), original);
        });
    }

    #[test]
    fn migration_keeps_weighted_amount_scale_and_missing_item_presence() {
        let raw = br#"{
            "schema_version":1,"tenant":"Fabricated Workshop","currency":"AUD","cutoff":"2026-09-30",
            "mapping":[
                {"mapping_id":"map-1","source_account":"100","target_account":"200","weight":"0.375"},
                {"mapping_id":"map-2","source_account":"100","target_account":"300","weight":"0.625"}
            ],
            "before":[
                {"row_id":"before-1","item_id":"item-1","account":"100",
                 "amount":"20.00","reference":"ref-1","tax_code":"NONE"}
            ],
            "after":[
                {"row_id":"after-1","item_id":"item-1","account":"200",
                 "amount":"7.50","reference":"ref-1","tax_code":"NONE"},
                {"row_id":"after-2","item_id":"item-1","account":"400",
                 "amount":"0.00","reference":"ref-1","tax_code":"NONE"}
            ]
        }"#;
        let source = SourceSnapshot::new(Path::new("schedule.json"), raw.to_vec());
        let result = review_snapshot(&source, "migration").unwrap();

        assert!(result.at("before_total").is_str("20.00"));
        assert!(result.at("after_total").is_str("7.50"));
        let differences = result.at("differences").as_array().unwrap();
        let [missing, added] =
            <&[_; 2]>::try_from(differences).expect("the missing and added mappings");
        assert!(missing.at("account").is_str("300"));
        assert!(missing.at("expected").is_str("12.50000"));
        assert!(missing.at("difference").is_str("-12.50000"));
        assert!(missing.at("presence").is_str("before"));
        assert!(added.at("account").is_str("400"));
        assert!(added.at("presence").is_str("after"));
    }

    #[test]
    fn migration_refuses_zero_weights_and_duplicate_account_pairs() {
        for mapping in [
            r#"[{"mapping_id":"map-1","source_account":"100","target_account":"200","weight":"0"}]"#,
            r#"[
                {"mapping_id":"map-1","source_account":"100","target_account":"200","weight":"0.5"},
                {"mapping_id":"map-2","source_account":"100","target_account":"200","weight":"0.5"}
            ]"#,
        ] {
            let raw = format!(
                r#"{{
                    "schema_version":1,"tenant":"Demo","currency":"AUD","cutoff":"2026-09-30",
                    "mapping":{mapping},
                    "before":[{{"row_id":"row-1","item_id":"item-1","account":"100",
                               "amount":"15.00","reference":"ref-1","tax_code":"NONE"}}],
                    "after":[]
                }}"#
            );
            let source = SourceSnapshot::new(Path::new("schedule.json"), raw.into_bytes());
            assert_eq!(
                review_snapshot(&source, "migration").unwrap_err(),
                "Mapping weights must be positive and source/target pairs unique."
            );
        }
    }

    #[test]
    fn interentity_refuses_an_entity_id_that_is_not_text() {
        let raw = br#"{
            "schema_version":1,"currency":"AUD","cutoff":"2026-09-30",
            "entities":[7,"demo-entity"],"records":[]
        }"#;
        let source = SourceSnapshot::new(Path::new("schedule.json"), raw.to_vec());
        assert_eq!(
            review_snapshot(&source, "interentity").unwrap_err(),
            "entity: expected non-blank text without outer spaces or controls."
        );
    }

    #[test]
    fn interentity_refuses_duplicate_entity_ids() {
        let raw = br#"{
            "schema_version":1,"currency":"AUD","cutoff":"2026-09-30",
            "entities":["demo-entity","demo-entity"],"records":[]
        }"#;
        let source = SourceSnapshot::new(Path::new("schedule.json"), raw.to_vec());
        assert_eq!(
            review_snapshot(&source, "interentity").unwrap_err(),
            "Entity IDs must be unique."
        );
    }

    #[test]
    fn schedule_text_is_redacted() {
        let token = concat!("Zq7Lm2Xv9Rt4Kp8Wn3", "Hs6Jd1Fb5Gc0Ya");
        crate::redact::begin();
        let read = redacted(Json::str(&format!("Bearer {token}")), "item");
        assert!(read.is_str("Bearer [REDACTED credential 1]"));
        // Text holding a lone surrogate (no UTF-8 form) is still redacted,
        // and the surrogate kept.
        let beside = PyStr(
            [0xD83D]
                .into_iter()
                .chain(PyStr::from(format!(" token={token}").as_str()).0)
                .collect(),
        );
        let read = redacted(Json::Str(beside), "item");
        let expected = PyStr(
            [0xD83D]
                .into_iter()
                .chain(PyStr::from(" token=[REDACTED credential 1]").0)
                .collect(),
        );
        assert_eq!(read.as_pystr(), Some(&expected));
        // A hexadecimal identifier stays as written in an id member only.
        let hex = Json::str(concat!("9f86d081884c7d659a2f", "eaa0c55ad015"));
        assert_eq!(redacted(hex.clone(), "item_id").as_pystr(), hex.as_pystr());
        assert!(redacted(hex, "reference").is_str("[REDACTED credential 2]"));
        // A whole schedule is redacted as it is read, so its review echoes no
        // credential.
        let raw = include_str!("../examples/schedules/rollforward.json").replacen(
            "Fabricated August cleaning",
            &format!("Fabricated August cleaning, portal Bearer {token}"),
            1,
        );
        let source = SourceSnapshot::new(Path::new("schedule.json"), raw.into_bytes());
        let review = pyjson::dumps(&review_snapshot(&source, "rollforward").unwrap(), false);
        assert!(!review.contains(token) && review.contains("portal Bearer [REDACTED credential"));
        // Half an emoji (`\ud83d` in JSON) beside a credential does not let
        // it through.
        let cut = include_str!("../examples/schedules/rollforward.json").replacen(
            "Fabricated August cleaning",
            &format!("token={token} \\ud83d"),
            1,
        );
        let source = SourceSnapshot::new(Path::new("schedule.json"), cut.into_bytes());
        let review = pyjson::dumps(&review_snapshot(&source, "rollforward").unwrap(), false);
        assert!(!review.contains(token) && review.contains("token=[REDACTED credential"));
    }

    #[test]
    fn a_duplicated_field_name_is_redacted_from_the_refusal() {
        let member = concat!("token=Wombat77", "plum");
        let raw = format!(r#"{{"{member}":1,"{member}":2}}"#);
        crate::redact::begin();
        let source = SourceSnapshot::new(Path::new("schedule.json"), raw.into_bytes());
        assert_eq!(
            review_snapshot(&source, "expenses").unwrap_err(),
            "Invalid schedule JSON: Duplicate JSON field: token=[REDACTED credential 1].."
        );
    }
}
