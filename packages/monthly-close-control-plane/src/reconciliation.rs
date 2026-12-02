// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Local transaction allocations. Suggestions never clear an item.
pub mod residuals;

use crate::{
    HashingReader, Result,
    decimal::{self, Decimal},
    isodate::{self, Date},
    loader::{self, SourceSnapshot},
    pycsv::{CsvStreamError, StreamDictReader},
    pyjson::{self, Json, LoadError, PyStr, StreamError},
    pypath, pytext,
};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs::File,
    io::{BufReader, Cursor, Read},
    path::{Path, PathBuf},
};

pub const COLUMNS: [&str; 9] = [
    "Tenant",
    "AccountID",
    "Currency",
    "TransactionID",
    "Date",
    "Reference",
    "Description",
    "Debit",
    "Credit",
];
pub const DECISION_COLUMNS: [&str; 4] = ["Group", "TransactionID", "Decision", "Note"];
pub const IDENTITY_COLUMNS: [&str; 3] = ["Tenant", "AccountID", "Currency"];
const MAX_RECONCILIATION_ITEMS: usize = 100_000;
pub const BOUNDARY: &str =
    "Review evidence only. Matching records an allocation; it does not approve a close.";

#[derive(Clone, Debug)]
struct Entry {
    date: Date,
    signed_cents: i64,
    transaction_id: Box<str>,
    reference: Box<str>,
    description: Box<str>,
}

fn money_to_cents(value: &Decimal) -> i128 {
    value.exact_cents().expect("validated money amount")
}

fn cents_to_fixed(cents: i128) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let abs = cents.unsigned_abs();
    format!("{sign}{}.{:02}", abs / 100, abs % 100)
}

impl Entry {
    fn to_json(&self, identity: &[PyStr; 3]) -> Json {
        let (debit, credit) = if self.signed_cents > 0 {
            (cents_to_fixed(i128::from(self.signed_cents)), "0.00".into())
        } else {
            (
                "0.00".into(),
                cents_to_fixed(-i128::from(self.signed_cents)),
            )
        };
        Json::Object(vec![
            (PyStr::from("Tenant"), Json::Str(identity[0].clone())),
            (PyStr::from("AccountID"), Json::Str(identity[1].clone())),
            (PyStr::from("Currency"), Json::Str(identity[2].clone())),
            (
                PyStr::from("TransactionID"),
                Json::str(&self.transaction_id),
            ),
            (PyStr::from("Date"), Json::str(&self.date.iso())),
            (PyStr::from("Reference"), Json::str(&self.reference)),
            (PyStr::from("Description"), Json::str(&self.description)),
            (PyStr::from("Debit"), Json::str(&debit)),
            (PyStr::from("Credit"), Json::str(&credit)),
        ])
    }
}

fn field(value: &Json, key: &str) -> String {
    let value = value.at(key).as_pystr().unwrap();
    value.to_utf8().unwrap_or_else(|| value.os_text())
}
pub fn date(raw: &str) -> Result<Date> {
    let bytes = raw.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes
            .iter()
            .enumerate()
            .any(|(i, c)| i != 4 && i != 7 && !c.is_ascii_digit())
    {
        return Err("Dates must use YYYY-MM-DD.".into());
    }
    if let Some(date) = isodate::date_fromisoformat(raw) {
        return Ok(date);
    }
    let year: i32 = raw[..4].parse().unwrap();
    let month: u32 = raw[5..7].parse().unwrap();
    let day: u32 = raw[8..].parse().unwrap();
    if year == 0 {
        return Err("year must be in 1..9999, not 0".into());
    }
    if !(1..=12).contains(&month) {
        return Err(format!("month must be in 1..12, not {month}"));
    }
    let maximum = (28..=31)
        .rev()
        .find(|&d| Date::new(year, month, d).is_some())
        .unwrap();
    Err(format!(
        "day {day} must be in range 1..{maximum} for month {month} in year {year}"
    ))
}
pub fn money(value: &str, field: &str, path: &Path, row: usize) -> Result<Decimal> {
    let amount = loader::parse_money(Some(value), field, row, path)?;
    if amount.exact_cents().is_none() {
        return Err(format!(
            "{}: {field} must be below 10^15 with at most two decimal places.",
            pypath::text(path)
        ));
    }
    Ok(amount)
}
pub fn fixed(value: &Decimal) -> String {
    value.format_places(2).expect("bounded transaction amount")
}
/// Swapping 2 digits of an amount changes it by a multiple of 9 cents, so each
/// nonzero balance difference that is one gets a hint naming a transposition
/// as a possible cause. It is only a lead: other errors leave such differences.
pub fn transposition_hints(pack: &Json) -> Vec<Json> {
    ["opening", "closing"]
        .into_iter()
        .filter_map(|side| {
            let amount = field(pack, &format!("{side}_difference"));
            let digits: u32 = amount.chars().filter_map(|c| c.to_digit(10)).sum();
            (digits.is_multiple_of(9) && digits != 0).then(|| {
                Json::str(&format!(
                    "The {side} difference of {amount} is divisible by 9, so 2 transposed digits in an amount are one possible cause. This is a hint, not a conclusion."
                ))
            })
        })
        .collect()
}

fn clean_entry_fields(
    path: &Path,
    row: usize,
    raw: [&str; 9],
    surrogate_mask: u16,
) -> Result<[String; 9]> {
    let mut out: [String; 9] = Default::default();
    for (col, value) in raw.into_iter().enumerate() {
        if (surrogate_mask & (1 << col)) != 0 {
            return Err(format!(
                "{}: row {row} {} contains a control or formatting character.",
                pypath::text(path),
                COLUMNS[col]
            ));
        }
        out[col] = loader::input_text(Some(value), COLUMNS[col], row, path, matches!(col, 5 | 6))?;
    }
    Ok(out)
}

fn fast_ascii_cents(raw: &str) -> Option<i128> {
    let bytes = raw.as_bytes();
    if bytes.is_empty() || bytes.len() > 18 || !bytes[0].is_ascii_digit() {
        return None;
    }
    let mut dot = None;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'.' && dot.is_none() {
            dot = Some(i);
        } else if !b.is_ascii_digit() {
            return None;
        }
    }
    let (whole, frac) = match dot {
        Some(pos) => (&raw[..pos], &raw[pos + 1..]),
        None => (raw, ""),
    };
    let int_part: i128 = whole.parse().ok()?;
    if int_part >= 1_000_000_000_000_000 {
        return None;
    }
    let frac_part = match frac.as_bytes() {
        [] if dot.is_none() => 0,
        [a] => i128::from(a - b'0') * 10,
        [a, b] => i128::from(a - b'0') * 10 + i128::from(b - b'0'),
        _ => return None,
    };
    Some(int_part * 100 + frac_part)
}

fn valid_transaction_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    crate::redact::is_marker(id)
        || (!bytes.is_empty()
            && bytes.len() <= 80
            && bytes[0].is_ascii_alphanumeric()
            && bytes
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-')))
}

fn parse_entry(
    expected_identity: [&str; 3],
    path: &Path,
    row: usize,
    raw: [&str; 9],
    surrogate_mask: u16,
) -> Result<Entry> {
    let [
        t,
        a,
        c,
        tx_id,
        raw_date,
        reference,
        description,
        raw_debit,
        raw_credit,
    ] = clean_entry_fields(path, row, raw, surrogate_mask)?;
    if [t.as_str(), a.as_str(), c.as_str()] != expected_identity {
        return Err(format!(
            "{}: row {row} belongs to a different tenant, account or currency.",
            pypath::text(path)
        ));
    }
    if !valid_transaction_id(&tx_id) {
        return Err(format!(
            "{}: row {row} has an invalid TransactionID.",
            pypath::text(path)
        ));
    }
    let when = date(&raw_date)?;
    let parse_side = |raw: &str, name: &str| match fast_ascii_cents(raw) {
        Some(cents) => Ok(cents),
        None => money(raw, name, path, row).map(|d| money_to_cents(&d)),
    };
    let debit = parse_side(&raw_debit, "Debit")?;
    let credit = parse_side(&raw_credit, "Credit")?;
    if debit < 0 || credit < 0 || (debit > 0) == (credit > 0) {
        return Err(format!(
            "{}: row {row} needs exactly one positive Debit or Credit.",
            pypath::text(path)
        ));
    }
    let signed_cents =
        i64::try_from(debit - credit).expect("validated transaction amount fits i64 cents");
    Ok(Entry {
        date: when,
        signed_cents,
        transaction_id: tx_id.into_boxed_str(),
        reference: reference.into_boxed_str(),
        description: description.into_boxed_str(),
    })
}

fn total_cents<'a>(items: impl IntoIterator<Item = &'a Entry>) -> i128 {
    items
        .into_iter()
        .map(|entry| i128::from(entry.signed_cents))
        .sum()
}

#[derive(Default, Debug)]
struct Notes {
    order: Vec<String>,
    values: BTreeMap<String, String>,
}
impl Notes {
    fn insert(&mut self, key: String, value: String) {
        if !self.values.contains_key(&key) {
            self.order.push(key.clone());
        }
        self.values.insert(key, value);
    }
    fn into_json(mut self) -> Json {
        Json::Object(
            self.order
                .into_iter()
                .map(|key| {
                    let value = self.values.remove(&key).unwrap();
                    (PyStr::from(key.as_str()), Json::str(&value))
                })
                .collect(),
        )
    }
}

fn opening_json_error(error: LoadError, diagnostic: Option<String>) -> String {
    format!(
        "Opening items are not readable JSON: {}",
        match error {
            LoadError::Invalid => diagnostic.unwrap(),
            LoadError::DuplicateKey(key) => format!(
                "JSON member {} appears more than once.",
                pytext::repr_os(&crate::redact::credentials(&key.os_text()))
            ),
            LoadError::Crash(reason) => reason,
        }
    )
}

struct OpeningMeta {
    previous: Date,
    balance: PyStr,
    notes: Vec<(PyStr, Json)>,
}

fn opening_meta(
    payload: Json,
    streamed_array: bool,
    identity: &Json,
    start: Date,
) -> Result<OpeningMeta> {
    let invalid_schema = "Opening items have an invalid schema or a different account identity.";
    let Json::Object(mut fields) = payload else {
        return Err(invalid_schema.into());
    };
    fields.retain(|(key, _)| !key.is("items"));
    let find = |k: &str| fields.iter().find(|(pk, _)| pk.is(k)).map(|(_, v)| v);
    if !streamed_array
        || fields.len() != 5
        || ["schema", "identity", "period_end", "balance", "notes"]
            .iter()
            .any(|k| find(k).is_none())
        || !find("schema").unwrap().is_str("clearing-carry-v1")
        || !pyjson::py_eq(find("identity").unwrap(), identity, true)
        || find("period_end").and_then(Json::as_pystr).is_none()
        || find("balance").and_then(Json::as_pystr).is_none()
    {
        return Err(invalid_schema.into());
    }
    let period_str = {
        let period_end = find("period_end").unwrap().as_pystr().unwrap();
        period_end.to_utf8().unwrap_or_else(|| period_end.os_text())
    };
    let balance = find("balance").unwrap().as_pystr().unwrap().clone();
    let notes_pos = fields.iter().position(|(k, _)| k.is("notes")).unwrap();
    let (_, Json::Object(notes)) = fields.swap_remove(notes_pos) else {
        return Err(invalid_schema.into());
    };
    let previous = date(&period_str)?;
    if isodate::ordinal(start) - isodate::ordinal(previous) != 1 {
        return Err("Opening items must come from the immediately preceding period.".into());
    }
    Ok(OpeningMeta {
        previous,
        balance,
        notes,
    })
}

fn opening_notes(notes: Vec<(PyStr, Json)>, items: &[Entry], path: &Path) -> Result<Notes> {
    let invalid_notes = "Opening review notes must name outstanding transaction IDs.";
    if notes.len() > items.len() {
        return Err(invalid_notes.into());
    }
    let ids: HashSet<&str> = items.iter().map(|e| e.transaction_id.as_ref()).collect();
    if notes.iter().any(|(key, value)| {
        value.as_pystr().is_none() || key.to_utf8().is_none_or(|k| !ids.contains(k.as_str()))
    }) {
        return Err(invalid_notes.into());
    }
    let mut result = Notes::default();
    for (key, value) in notes {
        let note = loader::json_input_text(&value, "Note", 0, path, false)?;
        result.insert(key.to_utf8().unwrap(), note);
    }
    Ok(result)
}

fn push_opening_item<R: Read>(
    stream: &mut pyjson::Stream<R>,
    path: &Path,
    expected_identity: [&str; 3],
    row: usize,
    items: &mut Vec<Entry>,
    first_item_err: &mut Option<String>,
) -> std::result::Result<(), LoadError> {
    if stream.peek(0) != Some(b'{' as u32) {
        let _ = stream.value()?;
        if first_item_err.is_none() {
            *first_item_err = Some("Opening items must be transaction objects.".into());
        }
        return Ok(());
    }
    let flat = stream.object_strings(COLUMNS)?;
    if first_item_err.is_none() {
        match flat {
            Some((fields, surrogate_mask)) => match parse_entry(
                expected_identity,
                path,
                row,
                fields.each_ref().map(String::as_str),
                surrogate_mask,
            ) {
                Ok(entry) => items.push(entry),
                Err(err) => *first_item_err = Some(err),
            },
            None => {
                *first_item_err = Some(format!(
                    "{}: row {row} must contain every transaction field as text.",
                    pypath::text(path),
                ));
            }
        }
    }
    Ok(())
}

fn read_opening_from<R: Read>(
    reader: R,
    path: &Path,
    identity: &Json,
    expected_identity: [&str; 3],
    start: Date,
) -> Result<(Vec<Entry>, Notes)> {
    let mut stream = pyjson::from_reader(reader);
    stream.strip_leading_bom();
    let mut items = Vec::new();
    let mut first_item_err: Option<String> = None;
    let parsed = stream.parse_object_with_array("items", |s, index| {
        push_opening_item(
            s,
            path,
            expected_identity,
            index + 1,
            &mut items,
            &mut first_item_err,
        )
    });
    stream.drain_for_stream_error();
    if let Some(stream_err) = stream.take_stream_error() {
        return Err(match stream_err {
            StreamError::Io(e) => loader::open_error(e, path, "Opening items"),
            StreamError::Utf8 => format!(
                "Opening items could not be read as UTF-8: {}.",
                pypath::text(path)
            ),
        });
    }
    let (payload, streamed_array) = parsed.map_err(|(e, d)| opening_json_error(e, d))?;
    let meta = opening_meta(payload, streamed_array, identity, start)?;
    if items.iter().any(|e| e.date > meta.previous) {
        return Err("Opening item dates cannot be later than their period end.".into());
    }
    if let Some(err) = first_item_err {
        return Err(err);
    }
    let balance = meta.balance.to_utf8().ok_or_else(|| {
        format!(
            "configuration: row 0 has invalid amount: {}.",
            pyjson::repr(&Json::Str(meta.balance))
        )
    })?;
    if total_cents(&items)
        != money_to_cents(&money(&balance, "amount", Path::new("configuration"), 0)?)
    {
        return Err("Opening items do not equal their recorded balance.".into());
    }
    let result_notes = opening_notes(meta.notes, &items, path)?;
    Ok((items, result_notes))
}

#[derive(Clone, Debug)]
struct Allocation {
    group: String,
    ids: Vec<String>,
    decision: String,
    note: String,
}
impl Allocation {
    fn json(&self) -> Json {
        Json::object([
            ("group", Json::str(&self.group)),
            (
                "ids",
                Json::Array(self.ids.iter().map(|s| Json::str(s)).collect()),
            ),
            ("decision", Json::str(&self.decision)),
            ("note", Json::str(&self.note)),
        ])
    }
}

fn csv_stream_error(error: CsvStreamError, path: &Path, label: &str) -> String {
    match error {
        CsvStreamError::Io(e) => loader::open_error(e, path, label),
        CsvStreamError::Utf8 => format!(
            "{label} could not be read as UTF-8: {}.",
            pypath::text(path)
        ),
        CsvStreamError::Csv(e) => {
            format!("{}: {label} is not valid CSV: {e}.", pypath::text(path))
        }
    }
}

fn stream_csv<const N: usize>(
    reader: impl std::io::BufRead,
    required: [&str; N],
    path: &Path,
    label: &str,
    missing_error: impl Fn(usize) -> String,
    mut on_row: impl FnMut(usize, [&str; N]) -> Result<()>,
) -> Result<()> {
    let mut csv = StreamDictReader::new(reader).map_err(|e| csv_stream_error(e, path, label))?;
    let finish = |csv: &mut StreamDictReader<_>, err: String| match csv.validate_remaining() {
        Ok(()) => err,
        Err(e) => csv_stream_error(e, path, label),
    };
    let col_map = match loader::check_csv_headers(csv.fieldnames.as_deref(), &required, path) {
        Ok(map) => map,
        Err(err) => return Err(finish(&mut csv, err)),
    };
    while let Some(row) = csv.next_record() {
        let number = csv.line_num();
        let row = match row {
            Ok(row) => row,
            Err(CsvStreamError::Csv(e)) => {
                return Err(finish(
                    &mut csv,
                    csv_stream_error(CsvStreamError::Csv(e), path, label),
                ));
            }
            Err(e) => return Err(csv_stream_error(e, path, label)),
        };
        if row.len() > N {
            return Err(finish(
                &mut csv,
                format!(
                    "{}: row {number} has more fields than its header.",
                    pypath::text(path)
                ),
            ));
        }
        if row.len() < N {
            return Err(finish(&mut csv, missing_error(number)));
        }
        let fields = std::array::from_fn(|i| row[col_map[i]].as_str());
        if let Err(err) = on_row(number, fields) {
            return Err(finish(&mut csv, err));
        }
    }
    Ok(())
}

fn read_decision_record(
    path: &Path,
    row_num: usize,
    raw: [&str; 4],
    escaped: bool,
    items: &BTreeMap<&str, usize>,
    seen: &mut BTreeSet<String>,
) -> Result<[String; 4]> {
    let mut record = [
        loader::input_text(Some(raw[0]), "Group", row_num, path, false)?,
        loader::input_text(Some(raw[1]), "TransactionID", row_num, path, false)?,
        loader::input_text(Some(raw[2]), "Decision", row_num, path, true)?,
        loader::input_text(Some(raw[3]), "Note", row_num, path, true)?,
    ];
    if escaped {
        for index in [0, 3] {
            if ["''", "'=", "'+", "'-", "'@"]
                .iter()
                .any(|s| record[index].starts_with(s))
            {
                record[index].remove(0);
            }
        }
    }
    if !["", "accept", "reject"].contains(&record[2].as_str()) {
        return Err("Decision must be blank, accept or reject.".into());
    }
    if !items.contains_key(record[1].as_str()) || !seen.insert(record[1].clone()) {
        return Err("Decisions contain an unknown or repeated transaction ID.".into());
    }
    Ok(record)
}

fn read_decisions_from(
    reader: impl std::io::BufRead,
    path: &Path,
    ordered: &[Entry],
    items: &BTreeMap<&str, usize>,
    escaped: bool,
) -> Result<Vec<Allocation>> {
    let mut groups: BTreeMap<String, Vec<[String; 4]>> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    stream_csv(
        reader,
        DECISION_COLUMNS,
        path,
        "Decisions",
        |_| "Every decisions row must contain all four fields.".into(),
        |row_num, raw| {
            let record = read_decision_record(path, row_num, raw, escaped, items, &mut seen)?;
            groups.entry(record[0].clone()).or_default().push(record);
            Ok(())
        },
    )?;
    let mut result = Vec::new();
    for (group, records) in groups {
        let (decision, note) = (records[0][2].clone(), records[0][3].clone());
        if records.len() < 2 || records.iter().any(|r| r[2] != decision || r[3] != note) {
            return Err(
                "Each group needs at least two items with the same decision and note.".into(),
            );
        }
        if !decision.is_empty() && note.is_empty() {
            return Err("Accepted and rejected groups need a review note.".into());
        }
        let mut ids: Vec<_> = records.into_iter().map(|r| r[1].clone()).collect();
        ids.sort_by_cached_key(|key| (ordered[items[key.as_str()]].date, key.clone()));
        if decision == "accept"
            && total_cents(ids.iter().map(|key| &ordered[items[key.as_str()]])) != 0
        {
            return Err(format!(
                "Accepted group {} does not sum to zero.",
                pytext::repr(&group)
            ));
        }
        result.push(Allocation {
            group,
            ids,
            decision,
            note,
        });
    }
    Ok(result)
}

/// The first day of the period before `start..=end`.
// shortcut: `clearing-carry-v1` does not record a period start, so this assumes
// the previous period had this one's shape: the same whole calendar months, or
// otherwise the same number of days. Recording the start needs a new carry schema.
fn previous_start(start: Date, end: Date) -> Option<Date> {
    let next = isodate::from_ordinal(isodate::ordinal(end) + 1)?;
    if start.day == 1 && next.day == 1 {
        let month = |d: Date| d.year * 12 + d.month.cast_signed() - 1;
        let first = month(start) * 2 - month(next);
        return Date::new(
            first.div_euclid(12),
            first.rem_euclid(12).cast_unsigned() + 1,
            1,
        );
    }
    isodate::from_ordinal(isodate::ordinal(start) * 2 - isodate::ordinal(end) - 1)
}
#[derive(Clone, Debug)]
pub struct ReconcileConfig {
    pub transactions: PathBuf,
    pub tenant: String,
    pub account_id: String,
    pub currency: String,
    pub period_start: String,
    pub period_end: String,
    pub opening_balance: String,
    pub closing_balance: String,
    pub opening_items: Option<PathBuf>,
    pub decisions: Option<PathBuf>,
    pub decisions_escaped: bool,
}

fn file_evidence(path: &Path, sha256: &str) -> Json {
    Json::object([
        (
            "file",
            Json::Str(PyStr::from_os_text(&pypath::decode_os(
                path.file_name().unwrap_or_default(),
            ))),
        ),
        ("sha256", Json::str(sha256)),
    ])
}

fn build_suggestions(
    outstanding: &[&Entry],
    allocations: &[Allocation],
    grouped: &BTreeSet<String>,
) -> Vec<Json> {
    let mut references: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
    for entry in outstanding {
        if !entry.reference.is_empty() && !grouped.contains(entry.transaction_id.as_ref()) {
            references.entry(&entry.reference).or_default().push(entry);
        }
    }
    let mut suggestions = Vec::new();
    let mut used_groups: BTreeSet<_> = allocations.iter().map(|a| a.group.clone()).collect();
    for (reference, rows) in references {
        if (2..=20).contains(&rows.len()) && total_cents(rows.iter().copied()) == 0 {
            let mut group = format!("S{}", suggestions.len() + 1);
            while used_groups.contains(&group) {
                group = format!("new-{group}");
            }
            used_groups.insert(group.clone());
            suggestions.push(Json::object([
                ("group", Json::str(&group)),
                (
                    "ids",
                    Json::Array(rows.iter().map(|e| Json::str(&e.transaction_id)).collect()),
                ),
                (
                    "reason",
                    Json::str(&format!(
                        "Shared reference {}; total 0.00.",
                        pytext::repr(reference)
                    )),
                ),
            ]));
        }
    }
    suggestions
}

struct ReconcileParams {
    identity: Json,
    identity_strs: [String; 3],
    start: Date,
    end: Date,
    opening_balance: Decimal,
    closing_balance: Decimal,
}

fn parse_params(config: &ReconcileConfig) -> Result<ReconcileParams> {
    if config.decisions_escaped && config.decisions.is_none() {
        return Err("--decisions-escaped requires --decisions.".into());
    }
    let raw = [&config.tenant, &config.account_id, &config.currency];
    let mut id_strs = Vec::with_capacity(3);
    for (key, value) in IDENTITY_COLUMNS.iter().zip(raw) {
        id_strs.push(loader::input_text(
            Some(value),
            key,
            0,
            Path::new("configuration"),
            false,
        )?);
    }
    let identity_strs: [String; 3] = id_strs.try_into().unwrap();
    let identity = Json::Object(
        IDENTITY_COLUMNS
            .iter()
            .zip(&identity_strs)
            .map(|(k, v)| (PyStr::from(*k), Json::str(v)))
            .collect(),
    );
    if identity_strs[2].len() != 3 || !identity_strs[2].bytes().all(|b| b.is_ascii_uppercase()) {
        return Err(
            "Currency must be a three-letter uppercase code; no conversion is performed.".into(),
        );
    }
    let (start, end) = (date(&config.period_start)?, date(&config.period_end)?);
    if start > end {
        return Err("Period start cannot be after period end.".into());
    }
    let cfg = Path::new("configuration");
    Ok(ReconcileParams {
        identity,
        identity_strs,
        start,
        end,
        opening_balance: money(&config.opening_balance, "amount", cfg, 0)?,
        closing_balance: money(&config.closing_balance, "amount", cfg, 0)?,
    })
}

fn read_transactions_from(
    reader: impl std::io::BufRead,
    path: &Path,
    expected_identity: [&str; 3],
    start: Date,
    end: Date,
    old_len: usize,
) -> Result<Option<Vec<Entry>>> {
    let remaining = MAX_RECONCILIATION_ITEMS.saturating_sub(old_len);
    let mut current = (old_len <= MAX_RECONCILIATION_ITEMS).then(Vec::new);
    stream_csv(
        reader,
        COLUMNS,
        path,
        "Transactions",
        |row| {
            format!(
                "{}: row {row} must contain every transaction field as text.",
                pypath::text(path)
            )
        },
        |row_num, raw| {
            let entry = parse_entry(expected_identity, path, row_num, raw, 0)?;
            if !(start <= entry.date && entry.date <= end) {
                return Err(format!(
                    "{}: row {row_num} falls outside the reporting period.",
                    pypath::text(path)
                ));
            }
            if let Some(rows) = &mut current {
                if rows.len() < remaining {
                    rows.push(entry);
                } else {
                    // Keep validating later CSV rows without retaining data we cannot use.
                    current = None;
                }
            }
            Ok(())
        },
    )?;
    Ok(current)
}

trait Sources {
    fn read_opening(
        &mut self,
        identity: &Json,
        expected: [&str; 3],
        start: Date,
    ) -> Result<(Vec<Entry>, Notes, Option<Json>)>;
    fn read_transactions(
        &mut self,
        expected: [&str; 3],
        start: Date,
        end: Date,
        old_len: usize,
    ) -> Result<(Option<Vec<Entry>>, Json)>;
    fn read_decisions(
        &mut self,
        ordered: &[Entry],
        items: &BTreeMap<&str, usize>,
        escaped: bool,
    ) -> Result<(Vec<Allocation>, Option<Json>)>;
}

struct DiskSources<'a> {
    tx_path: &'a Path,
    tx_file: Option<File>,
    open_path: Option<&'a Path>,
    open_file: Option<File>,
    dec_path: Option<&'a Path>,
    dec_file: Option<File>,
}

impl<'a> DiskSources<'a> {
    fn open(config: &'a ReconcileConfig) -> Result<Self> {
        let open_one = |p: &Path, label: &str| {
            crate::beneath::open(p).map_err(|e| loader::open_error(e, p, label))
        };
        Ok(Self {
            tx_path: &config.transactions,
            tx_file: Some(open_one(&config.transactions, "Transactions")?),
            open_path: config.opening_items.as_deref(),
            open_file: config
                .opening_items
                .as_deref()
                .map(|p| open_one(p, "Opening items"))
                .transpose()?,
            dec_path: config.decisions.as_deref(),
            dec_file: config
                .decisions
                .as_deref()
                .map(|p| open_one(p, "Decisions"))
                .transpose()?,
        })
    }
}

impl Sources for DiskSources<'_> {
    fn read_opening(
        &mut self,
        identity: &Json,
        expected: [&str; 3],
        start: Date,
    ) -> Result<(Vec<Entry>, Notes, Option<Json>)> {
        let (Some(path), Some(file)) = (self.open_path, self.open_file.take()) else {
            return Ok((Vec::new(), Notes::default(), None));
        };
        let mut reader = HashingReader::new(file);
        let (items, notes) = read_opening_from(&mut reader, path, identity, expected, start)?;
        Ok((items, notes, Some(file_evidence(path, &reader.finish()))))
    }
    fn read_transactions(
        &mut self,
        expected: [&str; 3],
        start: Date,
        end: Date,
        old_len: usize,
    ) -> Result<(Option<Vec<Entry>>, Json)> {
        let mut reader =
            BufReader::with_capacity(64 * 1024, HashingReader::new(self.tx_file.take().unwrap()));
        let current =
            read_transactions_from(&mut reader, self.tx_path, expected, start, end, old_len)?;
        let sha = reader.into_inner().finish();
        Ok((current, file_evidence(self.tx_path, &sha)))
    }
    fn read_decisions(
        &mut self,
        ordered: &[Entry],
        items: &BTreeMap<&str, usize>,
        escaped: bool,
    ) -> Result<(Vec<Allocation>, Option<Json>)> {
        let (Some(path), Some(file)) = (self.dec_path, self.dec_file.take()) else {
            return Ok((Vec::new(), None));
        };
        let mut reader = BufReader::with_capacity(64 * 1024, HashingReader::new(file));
        let allocations = read_decisions_from(&mut reader, path, ordered, items, escaped)?;
        let sha = reader.into_inner().finish();
        Ok((allocations, Some(file_evidence(path, &sha))))
    }
}

struct SnapshotSources {
    tx: SourceSnapshot,
    open: Option<SourceSnapshot>,
    dec: Option<SourceSnapshot>,
}

impl Sources for SnapshotSources {
    fn read_opening(
        &mut self,
        identity: &Json,
        expected: [&str; 3],
        start: Date,
    ) -> Result<(Vec<Entry>, Notes, Option<Json>)> {
        let Some(snap) = self.open.take() else {
            return Ok((Vec::new(), Notes::default(), None));
        };
        let (items, notes) = read_opening_from(
            Cursor::new(&snap.content),
            &snap.path,
            identity,
            expected,
            start,
        )?;
        Ok((items, notes, Some(file_evidence(&snap.path, &snap.sha256))))
    }
    fn read_transactions(
        &mut self,
        expected: [&str; 3],
        start: Date,
        end: Date,
        old_len: usize,
    ) -> Result<(Option<Vec<Entry>>, Json)> {
        let current = read_transactions_from(
            Cursor::new(&self.tx.content),
            &self.tx.path,
            expected,
            start,
            end,
            old_len,
        )?;
        Ok((current, file_evidence(&self.tx.path, &self.tx.sha256)))
    }
    fn read_decisions(
        &mut self,
        ordered: &[Entry],
        items: &BTreeMap<&str, usize>,
        escaped: bool,
    ) -> Result<(Vec<Allocation>, Option<Json>)> {
        let Some(snap) = self.dec.take() else {
            return Ok((Vec::new(), None));
        };
        let allocations = read_decisions_from(
            Cursor::new(&snap.content),
            &snap.path,
            ordered,
            items,
            escaped,
        )?;
        Ok((allocations, Some(file_evidence(&snap.path, &snap.sha256))))
    }
}

fn pack_extras(
    start: Date,
    end: Date,
    outstanding: &[&Entry],
    tx_ev: Json,
    open_ev: Option<Json>,
    dec_ev: Option<Json>,
) -> (Vec<Json>, Json) {
    let carried_over = previous_start(start, end).map_or_else(Vec::new, |cutoff| {
        outstanding
            .iter()
            .filter(|e| e.date < cutoff)
            .map(|e| Json::str(&e.transaction_id))
            .collect()
    });
    let sources = Json::Object(
        [
            ("transactions", Some(tx_ev)),
            ("opening_items", open_ev),
            ("decisions", dec_ev),
        ]
        .into_iter()
        .filter_map(|(k, ev)| ev.map(|v| (PyStr::from(k), v)))
        .collect(),
    );
    (carried_over, sources)
}

struct PackData<'a> {
    ordered: &'a [Entry],
    opening_ids: Vec<Json>,
    allocations: Vec<Allocation>,
    notes: Notes,
    tx_ev: Json,
    open_ev: Option<Json>,
    dec_ev: Option<Json>,
    old_cents: i128,
    movement_cents: i128,
}

fn apply_allocations<'a>(
    ordered: &'a [Entry],
    allocations: &[Allocation],
    notes: &mut Notes,
) -> (Vec<&'a Entry>, BTreeSet<String>) {
    let mut accepted = BTreeSet::new();
    let mut grouped = BTreeSet::new();
    for group in allocations {
        for key in &group.ids {
            grouped.insert(key.clone());
            if group.decision == "accept" {
                accepted.insert(key.as_str());
            }
            if !group.note.is_empty() {
                notes.insert(key.clone(), group.note.clone());
            }
        }
    }
    let outstanding = ordered
        .iter()
        .filter(|e| !accepted.contains(e.transaction_id.as_ref()))
        .collect();
    (outstanding, grouped)
}

fn pack_status(open_diff: i128, close_diff: i128, has_outstanding: bool) -> &'static str {
    if open_diff != 0 || close_diff != 0 {
        "BLOCKED"
    } else if has_outstanding {
        "REVIEW"
    } else {
        "PASS"
    }
}

fn base_fields(
    config: &ReconcileConfig,
    params: ReconcileParams,
    stats: [String; 6],
) -> Vec<(PyStr, Json)> {
    let [status, movement, open_diff, close_diff, out_total, _] = stats;
    vec![
        (
            PyStr::from("schema"),
            Json::str("clearing-reconciliation-v1"),
        ),
        (PyStr::from("status"), Json::str(&status)),
        (PyStr::from("identity"), params.identity),
        (PyStr::from("period_start"), Json::str(&config.period_start)),
        (PyStr::from("period_end"), Json::str(&config.period_end)),
        (
            PyStr::from("opening_balance"),
            Json::str(&fixed(&params.opening_balance)),
        ),
        (
            PyStr::from("closing_balance"),
            Json::str(&fixed(&params.closing_balance)),
        ),
        (PyStr::from("movement"), Json::str(&movement)),
        (PyStr::from("opening_difference"), Json::str(&open_diff)),
        (PyStr::from("closing_difference"), Json::str(&close_diff)),
        (PyStr::from("outstanding_total"), Json::str(&out_total)),
    ]
}

fn pack_fields(
    config: &ReconcileConfig,
    params: ReconcileParams,
    stats: [String; 5],
    data: PackData<'_>,
    outstanding: &[&Entry],
    suggestions: Vec<Json>,
    sources: Json,
) -> Json {
    let [status, movement, open_diff, close_diff, out_total] = stats;
    let id_keys = params
        .identity_strs
        .each_ref()
        .map(|s| PyStr::from(s.as_str()));
    let mut fields = base_fields(
        config,
        params,
        [
            status,
            movement,
            open_diff,
            close_diff,
            out_total,
            String::new(),
        ],
    );
    let tx_arr: Vec<Json> = data.ordered.iter().map(|e| e.to_json(&id_keys)).collect();
    let out_arr = if outstanding.len() == data.ordered.len() {
        tx_arr.clone()
    } else {
        let mut out = Vec::with_capacity(outstanding.len());
        let mut j = 0;
        for (entry, json) in data.ordered.iter().zip(&tx_arr) {
            if j < outstanding.len() && std::ptr::eq(entry, outstanding[j]) {
                out.push(json.clone());
                j += 1;
            }
        }
        out
    };
    fields.extend([
        (PyStr::from("transactions"), Json::Array(tx_arr)),
        (PyStr::from("opening_ids"), Json::Array(data.opening_ids)),
        (PyStr::from("outstanding"), Json::Array(out_arr)),
        (PyStr::from("suggestions"), Json::Array(suggestions)),
        (
            PyStr::from("decisions"),
            Json::Array(data.allocations.iter().map(Allocation::json).collect()),
        ),
        (PyStr::from("notes"), data.notes.into_json()),
        (PyStr::from("review_boundary"), Json::str(BOUNDARY)),
        (PyStr::from("source_sha256"), sources),
    ]);
    Json::Object(fields)
}

fn assemble_pack(
    config: &ReconcileConfig,
    params: ReconcileParams,
    mut data: PackData<'_>,
) -> Json {
    let (outstanding, grouped) =
        apply_allocations(data.ordered, &data.allocations, &mut data.notes);
    let suggestions = build_suggestions(&outstanding, &data.allocations, &grouped);
    let open_bal = money_to_cents(&params.opening_balance);
    let (open_diff, close_diff) = (
        data.old_cents - open_bal,
        open_bal + data.movement_cents - money_to_cents(&params.closing_balance),
    );
    let status = pack_status(open_diff, close_diff, !outstanding.is_empty());
    let (carried_over, sources) = pack_extras(
        params.start,
        params.end,
        &outstanding,
        data.tx_ev.clone(),
        data.open_ev.take(),
        data.dec_ev.take(),
    );
    let stats = [
        status.into(),
        cents_to_fixed(data.movement_cents),
        cents_to_fixed(open_diff),
        cents_to_fixed(close_diff),
        cents_to_fixed(total_cents(outstanding.iter().copied())),
    ];
    let mut pack = pack_fields(
        config,
        params,
        stats,
        data,
        &outstanding,
        suggestions,
        sources,
    );
    if !carried_over.is_empty() {
        pack.set("carried_over", Json::Array(carried_over));
    }
    let hints = transposition_hints(&pack);
    if !hints.is_empty() {
        pack.set("hints", Json::Array(hints));
    }
    pack
}

fn reconcile_sources(
    config: &ReconcileConfig,
    params: ReconcileParams,
    sources: &mut impl Sources,
) -> Result<Json> {
    let expected = params.identity_strs.each_ref().map(String::as_str);
    let (old, notes, open_ev) = sources.read_opening(&params.identity, expected, params.start)?;
    let old_cents = total_cents(&old);
    let opening_ids: Vec<_> = old.iter().map(|e| Json::str(&e.transaction_id)).collect();
    let (current, tx_ev) =
        sources.read_transactions(expected, params.start, params.end, old.len())?;
    let Some(current) = current else {
        return Err(
            "A reconciliation supports at most 100,000 outstanding and current items.".into(),
        );
    };
    let movement_cents = total_cents(&current);
    let mut ordered = old;
    ordered.extend(current);
    ordered.sort_by(|a, b| {
        a.date
            .cmp(&b.date)
            .then_with(|| a.transaction_id.cmp(&b.transaction_id))
    });
    let items: BTreeMap<&str, usize> = ordered
        .iter()
        .enumerate()
        .map(|(idx, e)| (e.transaction_id.as_ref(), idx))
        .collect();
    if items.len() != ordered.len() {
        return Err("Repeated TransactionID within or across opening and current items.".into());
    }
    let (allocations, dec_ev) =
        sources.read_decisions(&ordered, &items, config.decisions_escaped)?;
    Ok(assemble_pack(
        config,
        params,
        PackData {
            ordered: &ordered,
            opening_ids,
            allocations,
            notes,
            tx_ev,
            open_ev,
            dec_ev,
            old_cents,
            movement_cents,
        },
    ))
}

pub fn reconcile(config: &ReconcileConfig) -> Result<Json> {
    decimal::with_precision(40, || {
        let params = parse_params(config)?;
        let mut sources = DiskSources::open(config)?;
        reconcile_sources(config, params, &mut sources)
    })
}

pub fn reconcile_with(
    config: &ReconcileConfig,
    capture: &mut impl FnMut(&Path, &str) -> Result<SourceSnapshot>,
) -> Result<Json> {
    decimal::with_precision(40, || {
        let params = parse_params(config)?;
        let mut sources = SnapshotSources {
            tx: capture(&config.transactions, "Transactions")?,
            open: config
                .opening_items
                .as_deref()
                .map(|p| capture(p, "Opening items"))
                .transpose()?,
            dec: config
                .decisions
                .as_deref()
                .map(|p| capture(p, "Decisions"))
                .transpose()?,
        };
        reconcile_sources(config, params, &mut sources)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config() -> ReconcileConfig {
        ReconcileConfig {
            transactions: "transactions.csv".into(),
            tenant: "Synthetic".into(),
            account_id: "CLEAR".into(),
            currency: "AUD".into(),
            period_start: "2026-09-01".into(),
            period_end: "2026-09-30".into(),
            opening_balance: "0".into(),
            closing_balance: "0".into(),
            opening_items: None,
            decisions: None,
            decisions_escaped: false,
        }
    }
    const TRANSACTIONS: &str = "Tenant,AccountID,Currency,TransactionID,Date,Reference,Description,Debit,Credit\nSynthetic,CLEAR,AUD,T1,2026-09-01,Shared,Synthetic debit,100,0\nSynthetic,CLEAR,AUD,T2,2026-09-02,Shared,Synthetic credit,0,100\n";
    #[test]
    fn previous_start_follows_calendar_months_and_otherwise_days() {
        for (start, end, want) in [
            ("2026-08-01", "2026-08-31", "2026-07-01"),
            ("2026-03-01", "2026-03-31", "2026-02-01"),
            ("2026-01-01", "2026-01-31", "2025-12-01"),
            ("2026-10-01", "2026-12-31", "2026-07-01"),
            ("2026-08-08", "2026-08-14", "2026-08-01"),
        ] {
            let got = previous_start(date(start).unwrap(), date(end).unwrap());
            assert_eq!(got.unwrap().iso(), want, "{start} to {end}");
        }
    }
    /// One fabricated month: its transactions, the carry file it opens from and
    /// any decisions, as `reconcile` reads them.
    fn month(
        (start, end): (&str, &str),
        (opening, closing): (&str, &str),
        rows: &str,
        carry: Option<&[u8]>,
        decisions: &str,
    ) -> Json {
        let config = ReconcileConfig {
            period_start: start.into(),
            period_end: end.into(),
            opening_balance: opening.into(),
            closing_balance: closing.into(),
            opening_items: carry.map(|_| "opening.json".into()),
            decisions: (!decisions.is_empty()).then(|| "decisions.csv".into()),
            ..config()
        };
        let transactions = COLUMNS.join(",") + "\n" + rows;
        reconcile_with(&config, &mut |path, _| {
            Ok(SourceSnapshot::new(
                path,
                if path == Path::new("transactions.csv") {
                    transactions.as_bytes().to_vec()
                } else if path == Path::new("opening.json") {
                    carry.unwrap().to_vec()
                } else {
                    decisions.as_bytes().to_vec()
                },
            ))
        })
        .unwrap()
    }
    fn carried_forward(pack: &Json) -> Vec<u8> {
        crate::reconciliation_report::rendered(pack)
            .unwrap()
            .into_iter()
            .find(|(name, _)| name == "carry-forward.json")
            .unwrap()
            .1
    }

    #[test]
    fn opening_notes_must_refer_to_a_carried_transaction() {
        let previous = month(
            ("2026-09-01", "2026-09-30"),
            ("0", "0"),
            TRANSACTIONS.split_once('\n').unwrap().1,
            None,
            "",
        );
        let mut carry =
            pyjson::loads(std::str::from_utf8(&carried_forward(&previous)).unwrap()).unwrap();
        let identity = carry.at("identity").clone();
        let next = date("2026-10-01").unwrap();
        let read = |carry: &Json| {
            let source = SourceSnapshot::new(
                Path::new("opening.json"),
                pyjson::pretty(carry).into_bytes(),
            );
            read_opening_from(
                source.content.as_slice(),
                &source.path,
                &identity,
                ["Synthetic", "CLEAR", "AUD"],
                next,
            )
            .map(|(_, notes)| notes.into_json())
        };

        carry.set("notes", Json::object([("T2", Json::str("Révisé"))]));
        assert!(read(&carry).unwrap().at("T2").is_str("Révisé"));
        for notes in [
            Json::object([
                ("T1", Json::str("Valid")),
                ("missing", Json::str("Unknown")),
            ]),
            Json::object([("T1", Json::Null)]),
            Json::object([
                ("T1", Json::str("Valid")),
                ("T2", Json::str("Also valid")),
                ("missing", Json::str("Unknown")),
            ]),
        ] {
            carry.set("notes", notes);
            assert_eq!(
                read(&carry).unwrap_err(),
                "Opening review notes must name outstanding transaction IDs."
            );
        }
    }

    #[test]
    fn three_months_flag_only_an_item_carried_over_more_than_one_period() {
        let june = month(
            ("2026-06-01", "2026-06-30"),
            ("0", "100"),
            "Synthetic,CLEAR,AUD,stale,2026-06-12,Stale,Unmatched receipt,100,0\n",
            None,
            "",
        );
        assert!(june.get("carried_over").is_none());
        let july = month(
            ("2026-07-01", "2026-07-31"),
            ("100", "130"),
            "Synthetic,CLEAR,AUD,fresh,2026-07-20,Fresh,Later receipt,30,0\n",
            Some(&carried_forward(&june)),
            "",
        );
        assert!(july.get("carried_over").is_none());
        let carry = carried_forward(&july);
        let august = month(
            ("2026-08-01", "2026-08-31"),
            ("130", "130"),
            "",
            Some(&carry),
            "",
        );
        assert!(august.at("status").is_str("REVIEW"));
        let flagged = august.at("carried_over").as_array().unwrap();
        assert_eq!(flagged.len(), 1);
        assert!(flagged[0].is_str("stale"));
        let html = crate::reconciliation_report::render_html(&august).unwrap();
        assert!(html.contains("carried over more than one period: stale."));
        let settled = month(
            ("2026-08-01", "2026-08-31"),
            ("130", "30"),
            "Synthetic,CLEAR,AUD,paid,2026-08-03,Stale,Settlement,0,100\n",
            Some(&carry),
            "Group,TransactionID,Decision,Note\ng,stale,accept,Checked\ng,paid,accept,Checked\n",
        );
        assert!(settled.get("carried_over").is_none());
    }
    #[test]
    fn tied_dates_sort_allocations_by_id_and_blank_notes_preserve_carry_evidence() {
        let rows = concat!(
            "Synthetic,CLEAR,AUD,T2,2026-07-20,Shared,Synthetic credit,0,100\n",
            "Synthetic,CLEAR,AUD,T1,2026-07-20,Shared,Synthetic debit,100,0\n",
        );
        let july = month(
            ("2026-07-01", "2026-07-31"),
            ("0", "0"),
            rows,
            None,
            "Group,TransactionID,Decision,Note\nG,T2,,Reviewed July\nG,T1,,Reviewed July\n",
        );
        let august = month(
            ("2026-08-01", "2026-08-31"),
            ("0", "0"),
            "",
            Some(&carried_forward(&july)),
            "Group,TransactionID,Decision,Note\nG,T2,,\nG,T1,,\n",
        );

        for pack in [july, august] {
            assert!(pack.at("status").is_str("REVIEW"));
            let outstanding = pack.at("outstanding").as_array().unwrap();
            let [first, second] =
                <&[_; 2]>::try_from(outstanding).expect("both unsettled transactions");
            assert!(first.at("TransactionID").is_str("T1"));
            assert!(second.at("TransactionID").is_str("T2"));
            let allocation = &pack.at("decisions").as_array().unwrap()[0];
            let ids = allocation.at("ids").as_array().unwrap();
            let [first_id, second_id] = <&[_; 2]>::try_from(ids).expect("both allocation IDs");
            assert!(first_id.is_str("T1"));
            assert!(second_id.is_str("T2"));
            assert!(pack.at("notes").at("T1").is_str("Reviewed July"));
            assert!(pack.at("notes").at("T2").is_str("Reviewed July"));
        }
    }

    #[test]
    fn malformed_or_unreadable_sources_are_refused() {
        let error = reconcile_with(&config(), &mut |path, _| {
            // One heading longer than the CSV field limit of 131,072 characters.
            Ok(SourceSnapshot::new(path, "T".repeat(131_073).into_bytes()))
        })
        .unwrap_err();
        assert!(
            error.starts_with("transactions.csv: Transactions is not valid CSV: "),
            "{error}"
        );
        for (opening_items, decisions, label) in [
            (Some("opening.json".into()), None, "Opening items"),
            (None, Some("decisions.csv".into()), "Decisions"),
        ] {
            let config = ReconcileConfig {
                opening_items,
                decisions,
                ..config()
            };
            let error = reconcile_with(&config, &mut |path, _| {
                if path == Path::new("transactions.csv") {
                    Ok(SourceSnapshot::new(path, TRANSACTIONS.as_bytes().to_vec()))
                } else {
                    Err(format!("{label} is unreadable."))
                }
            })
            .unwrap_err();
            assert_eq!(error, format!("{label} is unreadable."));
        }
        let mut bad_open = config();
        bad_open.opening_items = Some("opening.json".into());
        let err = reconcile_with(&bad_open, &mut |path, _| {
            let b = if path == Path::new("transactions.csv") {
                TRANSACTIONS.as_bytes()
            } else {
                b"{}"
            };
            Ok(SourceSnapshot::new(path, b.to_vec()))
        });
        assert!(err.unwrap_err().contains("invalid schema"));
    }

    #[test]
    fn suggestions_leave_items_outstanding_until_an_explicit_accepted_allocation() {
        let mut config = config();
        let mut capture = |path: &Path, _: &str| {
            Ok(SourceSnapshot::new(
                path,
                if path == Path::new("transactions.csv") {
                    TRANSACTIONS.as_bytes().to_vec()
                } else {
                    b"Group,TransactionID,Decision,Note\nG,T1,accept,Synthetic review\nG,T2,accept,Synthetic review\n".to_vec()
                },
            ))
        };
        let suggested = reconcile_with(&config, &mut capture).unwrap();
        assert!(suggested.at("status").is_str("REVIEW"));
        assert_eq!(suggested.at("outstanding").as_array().unwrap().len(), 2);
        assert_eq!(suggested.at("suggestions").as_array().unwrap().len(), 1);
        config.decisions = Some("decisions.csv".into());
        let accepted = reconcile_with(&config, &mut capture).unwrap();
        assert!(accepted.at("status").is_str("PASS"));
        assert!(accepted.at("outstanding").as_array().unwrap().is_empty());
    }
    #[test]
    fn conflicting_balances_block_and_decision_configuration_fails_before_source_reads() {
        let mut config = config();
        config.closing_balance = "0.01".into();
        let result = reconcile_with(&config, &mut |path, _| {
            Ok(SourceSnapshot::new(path, TRANSACTIONS.as_bytes().to_vec()))
        })
        .unwrap();
        assert!(result.at("status").is_str("BLOCKED"));
        config.decisions_escaped = true;
        // A read would replace the refusal below with its own error.
        assert_eq!(
            reconcile_with(&config, &mut |_, _| Err("unexpected read".into())).unwrap_err(),
            "--decisions-escaped requires --decisions."
        );
    }
    #[test]
    fn money_limits_preserve_cent_equivalence_and_private_precision() {
        decimal::with_precision(40, || {
            assert_eq!(
                fixed(
                    &money(
                        "$999,999,999,999,999.9900",
                        "amount",
                        Path::new("configuration"),
                        0
                    )
                    .unwrap()
                ),
                "999999999999999.99"
            );
            for raw in ["1000000000000000", "-1000000000000000", "0.001"] {
                assert!(money(raw, "amount", Path::new("configuration"), 0).is_err());
            }
        });
    }
    #[test]
    fn oversized_reconciliation_refuses_before_checking_duplicate_ids() {
        let mut csv = COLUMNS.join(",") + "\n";
        for index in 0..100_000 {
            use std::fmt::Write;
            writeln!(
                csv,
                "Synthetic,CLEAR,AUD,T{index},2026-09-01,R,Synthetic,1,0"
            )
            .unwrap();
        }
        csv.push_str("Synthetic,CLEAR,AUD,T0,2026-09-01,R,Synthetic,1,0\n");
        // Rows past the limit are still validated, but no longer retained.
        csv.push_str("Synthetic,CLEAR,AUD,T100000,2026-09-01,R,Synthetic,1,0\n");
        let error = reconcile_with(&config(), &mut |path, _| {
            Ok(SourceSnapshot::new(path, csv.as_bytes().to_vec()))
        })
        .unwrap_err();
        assert_eq!(
            error,
            "A reconciliation supports at most 100,000 outstanding and current items."
        );

        csv.push_str("Synthetic,CLEAR,AUD,late,2026-08-31,R,Outside the period,1,0\n");
        let error = reconcile_with(&config(), &mut |path, _| {
            Ok(SourceSnapshot::new(path, csv.as_bytes().to_vec()))
        })
        .unwrap_err();
        assert_eq!(
            error,
            "transactions.csv: row 100004 falls outside the reporting period."
        );
    }
    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one carry scenario with its assertions"
    )]
    fn rendered_carry_retains_partial_groups_and_unrelated_net_zero_items() {
        let mut config = config();
        config.period_start = "2026-07-01".into();
        config.period_end = "2026-07-31".into();
        config.closing_balance = "43".into();
        config.decisions = Some("decisions.csv".into());
        let csv = COLUMNS.join(",") + "\n";
        let july = csv.clone()
            + "Synthetic,CLEAR,AUD,sale,2026-07-01,Partial,Sale,100,0\nSynthetic,CLEAR,AUD,part,2026-07-02,Partial,Payment,0,60\nSynthetic,CLEAR,AUD,original,2026-07-03,Reversal,Original,20,0\nSynthetic,CLEAR,AUD,reversal,2026-07-04,Reversal,Reversal,0,20\nSynthetic,CLEAR,AUD,batch,2026-07-05,Batch,Receivable,200,0\nSynthetic,CLEAR,AUD,payout,2026-07-06,Batch,Payout,0,197\nSynthetic,CLEAR,AUD,unrelated-dr,2026-07-10,Customer-A,Receipt,50,0\nSynthetic,CLEAR,AUD,unrelated-cr,2026-07-10,Customer-B,Payment,0,50\n";
        let july_decisions = "Group,TransactionID,Decision,Note\nreversed,original,accept,Checked reversal\nreversed,reversal,accept,Checked reversal\n";
        let first = reconcile_with(&config, &mut |path, _| {
            Ok(SourceSnapshot::new(
                path,
                if path == Path::new("transactions.csv") {
                    july.as_bytes()
                } else {
                    july_decisions.as_bytes()
                }
                .to_vec(),
            ))
        })
        .unwrap();
        assert!(first.at("status").is_str("REVIEW"));
        assert_eq!(first.at("outstanding").as_array().unwrap().len(), 6);
        let carry = crate::reconciliation_report::rendered(&first)
            .unwrap()
            .into_iter()
            .find(|(name, _)| name == "carry-forward.json")
            .unwrap()
            .1;
        config.period_start = "2026-08-01".into();
        config.period_end = "2026-08-31".into();
        config.opening_balance = "43".into();
        config.closing_balance = "0".into();
        config.opening_items = Some("opening.json".into());
        let august = csv
            + "Synthetic,CLEAR,AUD,final,2026-08-02,Partial,Final payment,0,40\nSynthetic,CLEAR,AUD,fee,2026-08-03,Batch,Fee already posted,0,3\n";
        let decisions = "Group,TransactionID,Decision,Note\nsettled,sale,accept,Checked payments\nsettled,part,accept,Checked payments\nsettled,final,accept,Checked payments\nbatch,batch,accept,Checked source fee\nbatch,payout,accept,Checked source fee\nbatch,fee,accept,Checked source fee\n";
        let second = reconcile_with(&config, &mut |path, _| {
            Ok(SourceSnapshot::new(
                path,
                if path == Path::new("transactions.csv") {
                    august.as_bytes()
                } else if path == Path::new("opening.json") {
                    &carry
                } else {
                    decisions.as_bytes()
                }
                .to_vec(),
            ))
        })
        .unwrap();
        assert!(second.at("status").is_str("REVIEW"));
        assert!(second.at("outstanding_total").is_str("0.00"));
        let outstanding = second.at("outstanding").as_array().unwrap();
        assert_eq!(outstanding.len(), 2);
        assert!(outstanding[0].at("TransactionID").is_str("unrelated-cr"));
        assert!(outstanding[1].at("TransactionID").is_str("unrelated-dr"));
        let rendered = crate::reconciliation_report::rendered(&second).unwrap();
        let csv = &rendered
            .iter()
            .find(|(name, _)| name == "outstanding.csv")
            .unwrap()
            .1;
        assert_eq!(
            String::from_utf8(csv.clone())
                .unwrap()
                .matches(",52,")
                .count(),
            2
        );
    }

    struct BrokenReader;
    impl Read for BrokenReader {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("broken stream"))
        }
    }

    #[test]
    fn streaming_readers_match_snapshots() {
        let dir = crate::test_support::TempDir::new();
        let (tx, open, dec) = (
            dir.join("tx.csv"),
            dir.join("open.json"),
            dir.join("dec.csv"),
        );
        let csv_crlf = "\u{feff}Tenant,AccountID,Currency,TransactionID,Date,Reference,Description,Debit,Credit\r\nSynthetic,CLEAR,AUD,T2,2026-09-02,S,Pay,0,50\r\n";
        let open_json = r#"{"schema":"clearing-carry-v1","identity":{"Tenant":"Synthetic","AccountID":"CLEAR","Currency":"AUD"},"period_end":"2026-08-31","balance":"-50.00","items":[{"Tenant":"Synthetic","AccountID":"CLEAR","Currency":"AUD","TransactionID":"T1","Date":"2026-08-15","Reference":"S","Description":"Credit","Debit":"0.00","Credit":"50.00"}],"notes":{}}"#;
        let dec_csv =
            "Group,TransactionID,Decision,Note\r\nG1,T1,reject,Hold\r\nG1,T2,reject,Hold\r\n";
        std::fs::write(&tx, csv_crlf).unwrap();
        std::fs::write(&open, open_json).unwrap();
        std::fs::write(&dec, dec_csv).unwrap();
        let disk_cfg = ReconcileConfig {
            transactions: tx.clone(),
            opening_balance: "-50.00".into(),
            closing_balance: "-100.00".into(),
            opening_items: Some(open),
            decisions: Some(dec),
            ..config()
        };
        let disk_pack = reconcile(&disk_cfg).unwrap();
        let snap_pack = reconcile_with(&disk_cfg, &mut SourceSnapshot::capture).unwrap();
        assert_eq!(
            pyjson::canonical_utf8(&disk_pack),
            pyjson::canonical_utf8(&snap_pack)
        );

        std::fs::write(&tx, [b'T', 0xFF]).unwrap();
        assert!(
            reconcile(&disk_cfg)
                .unwrap_err()
                .contains("could not be read as UTF-8")
        );
    }

    #[test]
    fn streaming_csv_errors_report_extra_cells_and_io() {
        let path = Path::new("tx.csv");
        let extra_row = format!(
            "{}\nSynthetic,CLEAR,AUD,T1,2026-09-01,R,D,1,0,extra\n",
            COLUMNS.join(",")
        );
        let (start, end) = (date("2026-09-01").unwrap(), date("2026-09-30").unwrap());
        let exp = ["Synthetic", "CLEAR", "AUD"];
        assert!(
            read_transactions_from(
                BufReader::new(extra_row.as_bytes()),
                path,
                exp,
                start,
                end,
                0
            )
            .unwrap_err()
            .contains("more fields than its header")
        );
        assert!(
            read_transactions_from(BufReader::new(BrokenReader), path, exp, start, end, 0)
                .unwrap_err()
                .contains("could not be read")
        );
    }

    #[test]
    fn fast_ascii_cents_and_config_errors_are_covered() {
        assert_eq!(fast_ascii_cents("10"), Some(1000));
        assert_eq!(fast_ascii_cents("10.5"), Some(1050));
        assert_eq!(fast_ascii_cents("10.05"), Some(1005));
        for slow in [
            "",
            "+10",
            "10.",
            "10.000",
            "1.2.3",
            "1000000000000000",
            "0000000000000000001",
        ] {
            assert_eq!(fast_ascii_cents(slow), None, "{slow}");
        }
        for mutate in [
            Box::new(|c: &mut ReconcileConfig| c.tenant.clear())
                as Box<dyn Fn(&mut ReconcileConfig)>,
            Box::new(|c: &mut ReconcileConfig| c.currency = "aud".into()),
            Box::new(|c: &mut ReconcileConfig| c.period_start = "2026-10-01".into()),
            Box::new(|c: &mut ReconcileConfig| c.opening_items = Some("missing-open.json".into())),
            Box::new(|c: &mut ReconcileConfig| c.decisions = Some("missing-dec.csv".into())),
        ] {
            let dir = crate::test_support::TempDir::new();
            let tx = dir.join("tx.csv");
            std::fs::write(&tx, TRANSACTIONS).unwrap();
            let mut cfg = ReconcileConfig {
                transactions: tx,
                ..config()
            };
            mutate(&mut cfg);
            assert!(reconcile(&cfg).is_err());
        }
    }

    #[test]
    fn entry_validation_and_duplicate_ids_are_covered() {
        let exp = ["Synthetic", "CLEAR", "AUD"];
        let p = Path::new("tx.csv");
        let ok = [
            "Synthetic",
            "CLEAR",
            "AUD",
            "T1",
            "2026-09-01",
            "",
            "",
            "$1,000.00",
            "0",
        ];
        assert!(parse_entry(exp, p, 2, ok, 0).is_ok());
        for (idx, val, want) in [
            (0, "Other", "different tenant"),
            (3, "@bad", "invalid TransactionID"),
            (8, "1", "exactly one positive"),
        ] {
            let mut row = [
                "Synthetic",
                "CLEAR",
                "AUD",
                "T1",
                "2026-09-01",
                "",
                "",
                "1",
                "0",
            ];
            row[idx] = val;
            assert!(parse_entry(exp, p, 2, row, 0).unwrap_err().contains(want));
        }
        let dup_csv = format!("{TRANSACTIONS}Synthetic,CLEAR,AUD,T1,2026-09-03,R,Dup,1,0\n");
        let err = reconcile_with(&config(), &mut |path, _| {
            Ok(SourceSnapshot::new(path, dup_csv.as_bytes().to_vec()))
        });
        assert!(err.unwrap_err().contains("Repeated TransactionID"));
    }

    #[test]
    fn decisions_validation_and_escaped_prefixes_are_covered() {
        let mut cfg = config();
        cfg.decisions = Some("decisions.csv".into());
        cfg.decisions_escaped = true;
        let run = |c: &ReconcileConfig, tx: &'static str, dec: &str| {
            reconcile_with(c, &mut |path, _| {
                let b = if path == Path::new("transactions.csv") {
                    tx.as_bytes()
                } else {
                    dec.as_bytes()
                };
                Ok(SourceSnapshot::new(path, b.to_vec()))
            })
        };
        let hdr = "Group,TransactionID,Decision,Note\n";
        let esc = format!("{hdr}'=G,T1,accept,'+Note\n'=G,T2,accept,'+Note\n");
        assert!(
            run(&cfg, TRANSACTIONS, &esc)
                .unwrap()
                .at("notes")
                .at("T1")
                .is_str("+Note")
        );
        for (rows, want) in [
            ("G,T1,bad,N\n", "Decision must be blank, accept or reject."),
            ("G,MISSING,accept,N\n", "unknown or repeated"),
            ("G,T1,accept,N\n", "at least two items"),
            ("G,T1,accept,\nG,T2,accept,\n", "need a review note"),
        ] {
            let dec = format!("{hdr}{rows}");
            assert!(
                run(&cfg, TRANSACTIONS, &dec).unwrap_err().contains(want),
                "{rows}"
            );
        }
        let bad_tx = "Tenant,AccountID,Currency,TransactionID,Date,Reference,Description,Debit,Credit\nSynthetic,CLEAR,AUD,T1,2026-09-01,R,D,100,0\nSynthetic,CLEAR,AUD,T2,2026-09-02,R,C,0,50\n";
        cfg.closing_balance = "50".into();
        let bad_dec = format!("{hdr}G,T1,accept,N\nG,T2,accept,N\n");
        assert!(
            run(&cfg, bad_tx, &bad_dec)
                .unwrap_err()
                .contains("does not sum to zero")
        );
    }

    #[test]
    fn streaming_opening_checks_error_precedence() {
        let dir = crate::test_support::TempDir::new();
        let open = dir.join("open.json");
        let id = Json::object([
            ("Tenant", Json::str("Synthetic")),
            ("AccountID", Json::str("CLEAR")),
            ("Currency", Json::str("AUD")),
        ]);
        let start = date("2026-09-01").unwrap();
        let exp = ["Synthetic", "CLEAR", "AUD"];
        let base_item = r#"{"Tenant":"Synthetic","AccountID":"CLEAR","Currency":"AUD","TransactionID":"T1","Date":"2026-08-01","Reference":"","Description":"","Debit":"1","Credit":"0"}"#;
        let wrap = |bal: &str, items: &str| {
            format!(
                r#"{{"schema":"clearing-carry-v1","identity":{{"Tenant":"Synthetic","AccountID":"CLEAR","Currency":"AUD"}},"period_end":"2026-08-31","balance":"{bal}","items":[{items}],"notes":{{}}}}"#
            )
        };
        let bad_surr = format!(
            "{},{}",
            base_item.replace("\"T1\"", "\"T\\ud800\""),
            base_item.replace("\"1\"", "\"bad\"")
        );
        let bad_amt = format!("{},123", base_item.replace("\"1\"", "\"bad\""));
        let bad_schema = r#"{"schema":"bad","identity":{"Tenant":"Synthetic","AccountID":"CLEAR","Currency":"AUD"},"period_end":"2026-08-31","balance":"1","items":[123],"notes":{}}"#;
        let wrong_period = r#"{"schema":"clearing-carry-v1","identity":{"Tenant":"Synthetic","AccountID":"CLEAR","Currency":"AUD"},"period_end":"2026-07-31","balance":"1","items":[],"notes":{}}"#;
        let wrong_bal = wrap("99", base_item);
        let cases: [(String, &str); 7] = [
            (
                wrap("0", "123"),
                "Opening items must be transaction objects.",
            ),
            (
                wrap("1", &bad_surr),
                "row 1 TransactionID contains a control or formatting character.",
            ),
            (wrap("1", &bad_amt), "row 1 has invalid Debit"),
            (wrap(r"1\ud800", base_item), "row 0 has invalid amount"),
            (bad_schema.into(), "invalid schema"),
            (wrong_period.into(), "immediately preceding period"),
            (wrong_bal, "do not equal their recorded balance"),
        ];
        for (doc, want) in cases {
            let err = read_opening_from(doc.as_bytes(), &open, &id, exp, start).unwrap_err();
            assert!(err.contains(want), "{err}");
        }
    }

    const BASE_OPENING_ITEM: &str = r#"{"Tenant":"Synthetic","AccountID":"CLEAR","Currency":"AUD","TransactionID":"T1","Date":"2026-08-01","Reference":"","Description":"","Debit":"1","Credit":"0"}"#;

    fn opening_doc(bal: &str, items: &str) -> String {
        format!(
            r#"{{"schema":"clearing-carry-v1","identity":{{"Tenant":"Synthetic","AccountID":"CLEAR","Currency":"AUD"}},"period_end":"2026-08-31","balance":"{bal}","items":[{items}],"notes":{{}}}}"#
        )
    }

    #[test]
    fn streaming_opening_reports_utf8_io_and_bom_errors() {
        let dir = crate::test_support::TempDir::new();
        let open = dir.join("open.json");
        let id = Json::object([
            ("Tenant", Json::str("Synthetic")),
            ("AccountID", Json::str("CLEAR")),
            ("Currency", Json::str("AUD")),
        ]);
        let start = date("2026-09-01").unwrap();
        let exp = ["Synthetic", "CLEAR", "AUD"];
        assert!(
            read_opening_from(&[b'{', 0xFF][..], &open, &id, exp, start)
                .unwrap_err()
                .contains("UTF-8")
        );
        assert!(
            read_opening_from(BrokenReader, &open, &id, exp, start)
                .unwrap_err()
                .contains("could not be read")
        );
        let bom_ok = opening_doc("1", BASE_OPENING_ITEM);
        let ok_bytes = format!("\u{feff}{bom_ok}");
        let double_bytes = format!("\u{feff}\u{feff}{bom_ok}");
        assert_eq!(
            read_opening_from(ok_bytes.as_bytes(), &open, &id, exp, start)
                .unwrap()
                .0
                .len(),
            1
        );
        assert!(
            read_opening_from(double_bytes.as_bytes(), &open, &id, exp, start)
                .unwrap_err()
                .contains("Unexpected UTF-8 BOM")
        );
        assert!(
            read_opening_from(b"{bad}\xff".as_slice(), &open, &id, exp, start)
                .unwrap_err()
                .contains("Opening items could not be read as UTF-8")
        );
    }

    #[test]
    fn streaming_opening_hashes_raw_bom_bytes() {
        let dir = crate::test_support::TempDir::new();
        let (tx, bom_open) = (dir.join("tx.csv"), dir.join("bom_open.json"));
        let csv_ok = "Tenant,AccountID,Currency,TransactionID,Date,Reference,Description,Debit,Credit\nSynthetic,CLEAR,AUD,T2,2026-09-02,S,Pay,0,1.00\n";
        let open_bytes = format!("\u{feff}{}", opening_doc("1", BASE_OPENING_ITEM)).into_bytes();
        std::fs::write(&tx, csv_ok).unwrap();
        std::fs::write(&bom_open, &open_bytes).unwrap();
        let pack = reconcile(&ReconcileConfig {
            transactions: tx,
            opening_balance: "1.00".into(),
            closing_balance: "0.00".into(),
            opening_items: Some(bom_open),
            decisions: None,
            ..config()
        })
        .unwrap();
        assert!(
            pack.at("source_sha256")
                .at("opening_items")
                .at("sha256")
                .is_str(&crate::sha256(&open_bytes))
        );
    }

    #[test]
    fn streaming_opening_orders_field_errors() {
        let dir = crate::test_support::TempDir::new();
        let open = dir.join("open.json");
        let id = Json::object([
            ("Tenant", Json::str("Synthetic")),
            ("AccountID", Json::str("CLEAR")),
            ("Currency", Json::str("AUD")),
        ]);
        let start = date("2026-09-01").unwrap();
        let exp = ["Synthetic", "CLEAR", "AUD"];
        let col0_and_surr = BASE_OPENING_ITEM
            .replace(r#""Tenant":"Synthetic""#, r#""Tenant":"""#)
            .replace(r#""Description":"""#, r#""Description":"\ud800""#);
        assert!(
            read_opening_from(
                opening_doc("1", &col0_and_surr).as_bytes(),
                &open,
                &id,
                exp,
                start
            )
            .unwrap_err()
            .contains("has an empty Tenant.")
        );
        let surr_desc =
            BASE_OPENING_ITEM.replace(r#""Description":"""#, r#""Description":"\ud800""#);
        assert!(
            read_opening_from(
                opening_doc("1", &surr_desc).as_bytes(),
                &open,
                &id,
                exp,
                start
            )
            .unwrap_err()
            .contains("row 1 Description contains a control or formatting character.")
        );
    }

    #[test]
    fn streaming_transactions_reports_trailing_utf8_and_field_limit() {
        let dir = crate::test_support::TempDir::new();
        let open = dir.join("open.json");
        let start = date("2026-09-01").unwrap();
        let end = date("2026-09-30").unwrap();
        let exp = ["Synthetic", "CLEAR", "AUD"];
        let mut tx_bad_utf8 = format!("{}\nSynthetic,bad\n", COLUMNS.join(",")).into_bytes();
        tx_bad_utf8.extend_from_slice(b"\xff\n");
        assert!(
            read_transactions_from(
                BufReader::new(tx_bad_utf8.as_slice()),
                &open,
                exp,
                start,
                end,
                0
            )
            .unwrap_err()
            .contains("Transactions could not be read as UTF-8")
        );

        let bad_csv_field = format!("{}\n{}", COLUMNS.join(","), "x".repeat(131_073));
        assert!(
            read_transactions_from(
                BufReader::new(bad_csv_field.as_bytes()),
                &open,
                exp,
                start,
                end,
                0
            )
            .unwrap_err()
            .contains("Transactions is not valid CSV")
        );
    }

    #[test]
    fn streaming_transactions_reports_bad_header_and_row_utf8() {
        let dir = crate::test_support::TempDir::new();
        let open = dir.join("open.json");
        let start = date("2026-09-01").unwrap();
        let end = date("2026-09-30").unwrap();
        let exp = ["Synthetic", "CLEAR", "AUD"];
        assert!(
            read_transactions_from(
                BufReader::new(b"Wrong,Header\n1,2\n".as_slice()),
                &open,
                exp,
                start,
                end,
                0
            )
            .unwrap_err()
            .contains("canonical schema mismatch")
        );

        let mut row_utf8 = format!("{}\n", COLUMNS.join(",")).into_bytes();
        row_utf8.extend_from_slice(b"\xff\n");
        assert!(
            read_transactions_from(
                BufReader::new(row_utf8.as_slice()),
                &open,
                exp,
                start,
                end,
                0
            )
            .unwrap_err()
            .contains("Transactions could not be read as UTF-8")
        );
    }
}
