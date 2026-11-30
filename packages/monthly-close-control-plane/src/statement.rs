// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! A bank statement's lines tied out: each running balance against the one
//! before it plus the line, each page's closing balance against its last
//! line, each page's opening balance against the page before, and the
//! statement's first and last balances against any stated apart from it.
//! A statement that ties can be written as a Xero CSV bank statement.
use crate::{
    Result,
    decimal::{self, Decimal},
    isodate::Date,
    loader::{self, SourceSnapshot},
    publication, pycsv,
    pyjson::Json,
    pypath, pytext, reconciliation, report,
};
use std::path::Path;

pub const COLUMNS: [&str; 8] = [
    "Account",
    "Page",
    "Kind",
    "Date",
    "Description",
    "Amount",
    "Balance",
    "Currency",
];
pub const BOUNDARY: &str = "Review evidence only. A statement whose lines tie shows that its own figures are arithmetically consistent, not that it is genuine, complete or reconciled to the ledger.";
pub const XERO_FILE: &str = "xero-statement.csv";
/// Xero Central, 'Import a bank statement in CSV format' (read 30 November
/// 2026): a CSV bank statement of more than 100,000 rows cannot be imported.
const XERO_ROWS: usize = 100_000;

struct Row {
    number: usize,
    page: u32,
    kind: String,
    date: Date,
    description: String,
    amount: Option<Decimal>,
    balance: Decimal,
}

/// The opening and closing balances stated apart from the statement's pages,
/// such as the balances on its cover or in the bank's records.
#[derive(Default)]
struct Stated {
    opening: Option<Decimal>,
    closing: Option<Decimal>,
}

/// `-0.00` is not a figure a statement prints; refuse it rather than guess its sign.
fn negative_zero(raw: &str, amount: &Decimal) -> bool {
    amount.is_zero() && pytext::strip(raw).starts_with('-')
}

fn stated_balance(flag: &str, raw: Option<&str>) -> Result<Option<Decimal>> {
    let Some(raw) = raw else { return Ok(None) };
    match reconciliation::money(raw, flag, Path::new(flag), 0) {
        Ok(amount) if !negative_zero(raw, &amount) => Ok(Some(amount)),
        _ => Err(format!(
            "{flag} must be an amount below 10^15 with at most two decimal places, such as 1000.00 or -25.50, and not a negative zero."
        )),
    }
}

fn load(source: &SourceSnapshot, currency: &str) -> Result<(String, Vec<Row>)> {
    let path = crate::pypath::text(&source.path);
    let mut account = None;
    let mut rows = Vec::new();
    for row in loader::csv_rows(source, &COLUMNS, "Statement")? {
        let row = row?;
        let name = row.text("Account", false)?;
        if *account.get_or_insert_with(|| name.clone()) != name {
            return Err(format!(
                "{path}: row {} is for a second account; a statement must be for one account, so tie out each account separately.",
                row.number
            ));
        }
        rows.push(parse(&row, &path, source, currency)?);
    }
    if rows.is_empty() {
        return Err(format!("{path}: no statement rows were supplied."));
    }
    Ok((account.unwrap_or_default(), rows))
}

fn parse(row: &loader::CsvRow, path: &str, source: &SourceSnapshot, currency: &str) -> Result<Row> {
    let text = |field| row.text(field, matches!(field, "Description" | "Amount"));
    let refuse = |what: String| Err(format!("{path}: row {} {what}", row.number));
    // The shared bound check names the field but not the row; name the row here.
    let money = |raw: &str, field: &str| {
        let prefix = format!("{path}: {field} ");
        let rest = match reconciliation::money(raw, field, &source.path, row.number) {
            Ok(amount) if !negative_zero(raw, &amount) => return Ok(amount),
            Ok(_) => "is a negative zero; give it as 0.00.".to_owned(),
            Err(error) => match error.strip_prefix(&prefix) {
                Some(rest) => rest.to_owned(),
                None => return Err(error),
            },
        };
        Err(format!("{path}: row {} {field} {rest}", row.number))
    };
    if text("Currency")? != currency {
        return refuse(format!(
            "is not in the declared --currency {}.",
            pytext::repr(currency)
        ));
    }
    let Ok(page) = text("Page")?.parse::<u32>() else {
        return refuse("Page must be a whole number from 1.".into());
    };
    let kind = text("Kind")?;
    if !["OPENING", "LINE", "CLOSING"].contains(&kind.as_str()) {
        return refuse("Kind must be OPENING, LINE or CLOSING.".into());
    }
    let raw = text("Amount")?;
    let amount = match (kind.as_str(), raw.is_empty()) {
        ("LINE", true) => return refuse("is a LINE with no Amount.".into()),
        ("LINE", false) => Some(money(&raw, "Amount")?),
        (_, false) => {
            return refuse(format!(
                "has an Amount, but {kind} rows carry a Balance only."
            ));
        }
        (_, true) => None,
    };
    Ok(Row {
        number: row.number,
        page,
        kind,
        date: row.date("Date")?,
        description: text("Description")?,
        amount,
        balance: money(&text("Balance")?, "Balance")?,
    })
}

/// Ties out the statement at `path`. With `output`, which must be a new
/// directory outside version control whatever the result, a statement that
/// passes and has lines is also written there as a Xero CSV bank statement,
/// and `xero_csv_note` says why any other is not.
pub fn statement_tie_out(
    path: &Path,
    currency: &str,
    opening: Option<&str>,
    closing: Option<&str>,
    output: Option<&Path>,
) -> Result<Json> {
    if currency.len() != 3 || !currency.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err("Declare a three-letter currency, such as AUD.".into());
    }
    decimal::with_precision(40, || {
        let stated = Stated {
            opening: stated_balance("--opening", opening)?,
            closing: stated_balance("--closing", closing)?,
        };
        if let Some(output) = output {
            publication::require_new_output(output)?;
        }
        let source = SourceSnapshot::capture(path, "Statement")?;
        let (mut result, rows) = review(&source, currency, &stated)?;
        if let Some(output) = output {
            let (written, note) = if !result.at("status").is_str("PASS") {
                (
                    Json::Null,
                    Some("The statement lists findings, so no file was written."),
                )
            } else if let Some(csv) = xero_csv(&rows)? {
                let directory =
                    publication::write_new_files(output, || Ok(vec![(XERO_FILE.into(), csv)]))?;
                (Json::str(&pypath::text(&directory.join(XERO_FILE))), None)
            } else {
                (
                    Json::Null,
                    Some(
                        "The statement has no lines, so Xero has nothing to import and no file was written.",
                    ),
                )
            };
            result.set("xero_csv", written);
            result.set("xero_csv_note", note.map_or(Json::Null, Json::str));
        }
        Ok(result)
    })
}

/// The statement's lines as a Xero CSV bank statement: a header row, then one
/// row per line with its date as DD/MM/YYYY and its signed amount. Opening and
/// closing balances and the account are left out, as Xero asks. `None` when
/// the statement has no lines, as Xero has nothing to import.
fn xero_csv(rows: &[Row]) -> Result<Option<Vec<u8>>> {
    let lines: Vec<_> = rows
        .iter()
        .filter_map(|row| Some((row, row.amount.as_ref()?)))
        .collect();
    if lines.is_empty() {
        return Ok(None);
    }
    if lines.len() >= XERO_ROWS {
        return Err(format!(
            "The statement has {} lines, and Xero imports at most {XERO_ROWS} rows including the header; tie out and write it in shorter statements.",
            lines.len()
        ));
    }
    let mut csv = pycsv::write_record(&["Date", "Amount", "Description"]);
    for (row, amount) in lines {
        let date = format!(
            "{:02}/{:02}/{:04}",
            row.date.day, row.date.month, row.date.year
        );
        let description = report::csv_safe(&row.description);
        csv.push_str(&pycsv::write_record(&[
            &date,
            &reconciliation::fixed(amount),
            &description,
        ]));
    }
    Ok(Some(csv.into_bytes()))
}

fn break_json(code: &str, row: &Row, expected: &Decimal, reason: String) -> Json {
    Json::object([
        ("code", Json::str(code)),
        ("row", Json::int(row.number as i64)),
        ("page", Json::int(i64::from(row.page))),
        ("date", Json::str(&row.date.iso())),
        ("expected", Json::str(&reconciliation::fixed(expected))),
        ("stated", Json::str(&reconciliation::fixed(&row.balance))),
        (
            "difference",
            Json::str(&reconciliation::fixed(&row.balance.sub(expected).value)),
        ),
        ("reason", Json::str(&reason)),
    ])
}

/// The walk through a statement's rows in file order. Each page is an
/// OPENING row, its LINE rows and a CLOSING row; pages run 1, 2, 3 in order.
#[derive(Default)]
struct Walk {
    path: String,
    findings: Vec<Json>,
    /// The balance the open page has reached; `None` between pages.
    running: Option<Decimal>,
    last_closing: Option<Decimal>,
    page: u32,
    previous_date: Option<Date>,
    lines: i64,
}

impl Walk {
    fn row(&mut self, row: &Row) -> Result<()> {
        if self.previous_date.is_some_and(|date| row.date < date) {
            return Err(format!(
                "{}: row {} is dated before the row above it; supply the statement in its printed order.",
                self.path, row.number
            ));
        }
        self.previous_date = Some(row.date);
        if row.kind == "OPENING" {
            self.open(row)
        } else {
            self.carry(row)
        }
    }

    fn open(&mut self, row: &Row) -> Result<()> {
        if self.running.is_some() || row.page != self.page + 1 {
            return Err(format!(
                "{}: row {} opens page {} out of order; each page runs OPENING, LINE rows, CLOSING, from page 1 with none missing.",
                self.path, row.number, row.page
            ));
        }
        self.page = row.page;
        if let Some(closing) = &self.last_closing
            && row.balance != *closing
        {
            let reason = format!(
                "Page {} opens at {}, but page {} closed at {}.",
                row.page,
                reconciliation::fixed(&row.balance),
                row.page - 1,
                reconciliation::fixed(closing)
            );
            let finding = break_json("STATEMENT_PAGE_BREAK", row, closing, reason);
            self.findings.push(finding);
        }
        self.running = Some(row.balance.clone());
        Ok(())
    }

    /// A LINE carries the running balance forward; a CLOSING row ends the page.
    fn carry(&mut self, row: &Row) -> Result<()> {
        let Some(before) = self.running.take().filter(|_| row.page == self.page) else {
            return Err(format!(
                "{}: row {} is a {} row outside an opened page {}.",
                self.path, row.number, row.kind, row.page
            ));
        };
        let stated = reconciliation::fixed(&row.balance);
        let (expected, code, reason) = match &row.amount {
            Some(amount) => {
                let expected = before.add(amount).value;
                let reason = format!(
                    "The running balance {stated} is not the balance above it plus this line ({}).",
                    reconciliation::fixed(&expected)
                );
                (expected, "STATEMENT_RUNNING_BREAK", reason)
            }
            None => {
                let reason = format!(
                    "Page {} closes at {stated}, but its lines run to {}.",
                    row.page,
                    reconciliation::fixed(&before)
                );
                (before, "STATEMENT_CLOSING_BREAK", reason)
            }
        };
        if row.balance != expected {
            self.findings.push(break_json(code, row, &expected, reason));
        }
        if row.amount.is_some() {
            self.lines += 1;
            self.running = Some(row.balance.clone());
        } else {
            self.last_closing = Some(row.balance.clone());
        }
        Ok(())
    }
}

/// The statement's first and last balances against those stated apart from it.
/// The walk has refused a statement that does not start with page 1's OPENING
/// row or end with its last page's CLOSING row, which carries `closing`.
fn against_stated(stated: &Stated, rows: &[Row], closing: &Decimal, findings: &mut Vec<Json>) {
    let (first, last) = (&rows[0], &rows[rows.len() - 1]);
    if let Some(opening) = &stated.opening
        && first.balance != *opening
    {
        let reason = format!(
            "The statement opens at {}, but --opening states {}.",
            reconciliation::fixed(&first.balance),
            reconciliation::fixed(opening)
        );
        let finding = break_json("STATEMENT_STATED_OPENING_BREAK", first, opening, reason);
        findings.insert(0, finding);
    }
    if let Some(expected) = &stated.closing
        && closing != expected
    {
        let reason = format!(
            "The statement closes at {}, but --closing states {}.",
            reconciliation::fixed(closing),
            reconciliation::fixed(expected)
        );
        let finding = break_json("STATEMENT_STATED_CLOSING_BREAK", last, expected, reason);
        findings.push(finding);
    }
}

fn review(source: &SourceSnapshot, currency: &str, stated: &Stated) -> Result<(Json, Vec<Row>)> {
    let (account, rows) = load(source, currency)?;
    let mut walk = Walk {
        path: crate::pypath::text(&source.path),
        ..Walk::default()
    };
    for row in &rows {
        walk.row(row)?;
    }
    let (Some(closing), None) = (&walk.last_closing, &walk.running) else {
        return Err(format!(
            "{}: page {} has no CLOSING row after row {}; supply every page in full.",
            walk.path,
            walk.page,
            rows[rows.len() - 1].number
        ));
    };
    against_stated(stated, &rows, closing, &mut walk.findings);
    let status = if walk.findings.is_empty() {
        "PASS"
    } else {
        "REVIEW"
    };
    let result = Json::object([
        ("schema_version", Json::int(1)),
        ("status", Json::str(status)),
        ("account", Json::str(&account)),
        ("currency", Json::str(currency)),
        ("boundary", Json::str(BOUNDARY)),
        (
            "source_sha256",
            Json::object([("statement", Json::str(&source.sha256))]),
        ),
        ("page_count", Json::int(i64::from(walk.page))),
        ("line_count", Json::int(walk.lines)),
        (
            "opening_balance",
            Json::str(&reconciliation::fixed(&rows[0].balance)),
        ),
        (
            "closing_balance",
            Json::str(&reconciliation::fixed(closing)),
        ),
        ("findings", Json::Array(walk.findings)),
    ]);
    Ok((result, rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "Account,Page,Kind,Date,Description,Amount,Balance,Currency\n";

    /// `(page, kind, date, amount, balance)` rows for one account in AUD.
    fn run(rows: &[(&str, &str, &str, &str, &str)]) -> Result<Json> {
        run_stated(rows, None, None).map(|(result, _)| result)
    }

    /// `run` with `--opening` and `--closing`, also returning the parsed rows.
    fn run_stated(
        rows: &[(&str, &str, &str, &str, &str)],
        opening: Option<&str>,
        closing: Option<&str>,
    ) -> Result<(Json, Vec<Row>)> {
        let mut text = HEADER.to_owned();
        for (page, kind, date, amount, balance) in rows {
            text.push_str(&format!(
                "Fabricated cheque account,{page},{kind},{date},Item,{amount},{balance},AUD\n"
            ));
        }
        let source = SourceSnapshot::new(Path::new("statement.csv"), text.into_bytes());
        decimal::with_precision(40, || {
            let stated = Stated {
                opening: stated_balance("--opening", opening)?,
                closing: stated_balance("--closing", closing)?,
            };
            review(&source, "AUD", &stated)
        })
    }

    fn codes(result: &Json) -> Vec<(String, String)> {
        result
            .at("findings")
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                let text = |key| f.at(key).as_pystr().unwrap().to_utf8().unwrap();
                (text("code"), text("difference"))
            })
            .collect()
    }

    const TIES: [(&str, &str, &str, &str, &str); 7] = [
        ("1", "OPENING", "2026-09-01", "", "1000.00"),
        ("1", "LINE", "2026-09-02", "-250.00", "750.00"),
        ("1", "LINE", "2026-09-03", "100.50", "850.50"),
        ("1", "CLOSING", "2026-09-15", "", "850.50"),
        ("2", "OPENING", "2026-09-15", "", "850.50"),
        ("2", "LINE", "2026-09-20", "-50.50", "800.00"),
        ("2", "CLOSING", "2026-09-30", "", "800.00"),
    ];

    #[test]
    fn a_statement_whose_figures_tie_passes() {
        let result = run(&TIES).unwrap();
        assert!(result.at("status").is_str("PASS"), "{:?}", codes(&result));
        assert_eq!(result.at("page_count").as_plain_int(), Some(&2.into()));
        assert_eq!(result.at("line_count").as_plain_int(), Some(&3.into()));
        assert!(result.at("opening_balance").is_str("1000.00"));
        assert!(result.at("closing_balance").is_str("800.00"));
    }

    #[test]
    fn a_page_with_no_lines_closes_at_its_opening() {
        let empty = |closing| {
            run(&[
                ("1", "OPENING", "2026-09-01", "", "10.00"),
                ("1", "CLOSING", "2026-09-30", "", closing),
            ])
            .unwrap()
        };
        assert!(empty("10.00").at("status").is_str("PASS"));
        assert_eq!(
            codes(&empty("12.00")),
            [("STATEMENT_CLOSING_BREAK".into(), "2.00".into())]
        );
    }

    #[test]
    fn one_mistyped_balance_breaks_two_equations() {
        let result = run(&[
            ("1", "OPENING", "2026-09-01", "", "100.00"),
            ("1", "LINE", "2026-09-02", "10.00", "111.00"),
            ("1", "CLOSING", "2026-09-30", "", "110.00"),
        ])
        .unwrap();
        assert_eq!(
            codes(&result),
            [
                ("STATEMENT_RUNNING_BREAK".into(), "1.00".into()),
                ("STATEMENT_CLOSING_BREAK".into(), "-1.00".into()),
            ]
        );
    }

    #[test]
    fn running_closing_and_page_breaks_are_listed() {
        let mut rows = TIES;
        rows[2].4 = "851.50"; // the running balance is a dollar out
        rows[3].4 = "851.50"; // so the closing follows it, and ties
        rows[4].4 = "850.50"; // page 2 opens where page 1 should have closed
        rows[6].4 = "799.00"; // page 2's closing is a dollar under its lines
        let result = run(&rows).unwrap();
        assert!(result.at("status").is_str("REVIEW"));
        assert_eq!(
            codes(&result),
            [
                ("STATEMENT_RUNNING_BREAK".into(), "1.00".into()),
                ("STATEMENT_PAGE_BREAK".into(), "-1.00".into()),
                ("STATEMENT_CLOSING_BREAK".into(), "-1.00".into()),
            ]
        );
        let reasons: Vec<_> = result
            .at("findings")
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f.at("reason").as_pystr().unwrap().to_utf8().unwrap())
            .collect();
        assert_eq!(
            reasons,
            [
                "The running balance 851.50 is not the balance above it plus this line (850.50).",
                "Page 2 opens at 850.50, but page 1 closed at 851.50.",
                "Page 2 closes at 799.00, but its lines run to 800.00.",
            ]
        );
    }

    type Rows = Vec<(
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        &'static str,
    )>;

    type Edit = fn(&mut Rows);

    fn refused(edit: Edit) -> String {
        let mut rows = TIES.to_vec();
        edit(&mut rows);
        run(&rows).unwrap_err()
    }

    #[test]
    fn pages_out_of_order_are_refused() {
        let order = "each page runs OPENING, LINE rows, CLOSING, from page 1 with none missing.";
        let missing_page = refused(|rows| rows[4..].iter_mut().for_each(|row| row.0 = "3"));
        assert_eq!(
            missing_page,
            format!("statement.csv: row 6 opens page 3 out of order; {order}")
        );
        let opened_twice =
            refused(|rows| rows.insert(1, ("1", "OPENING", "2026-09-01", "", "1.00")));
        assert_eq!(
            opened_twice,
            format!("statement.csv: row 3 opens page 1 out of order; {order}")
        );
        assert_eq!(
            refused(|rows| rows.insert(0, ("1", "LINE", "2026-09-01", "1.00", "1.00"))),
            "statement.csv: row 2 is a LINE row outside an opened page 1."
        );
        assert_eq!(
            refused(|rows| rows.truncate(6)),
            "statement.csv: page 2 has no CLOSING row after row 7; supply every page in full."
        );
        assert_eq!(
            refused(|rows| rows[2].2 = "2026-08-31"),
            "statement.csv: row 4 is dated before the row above it; supply the statement in its printed order."
        );
    }

    #[test]
    fn malformed_rows_are_refused() {
        let cases: [(Edit, &str); 10] = [
            (
                |rows| rows[0].3 = "1.00",
                "row 2 has an Amount, but OPENING rows carry a Balance only.",
            ),
            (|rows| rows[1].3 = "", "row 3 is a LINE with no Amount."),
            (
                |rows| rows[1].1 = "FEE",
                "row 3 Kind must be OPENING, LINE or CLOSING.",
            ),
            (
                |rows| rows[0].0 = "one",
                "row 2 Page must be a whole number from 1.",
            ),
            (|rows| rows.clear(), "no statement rows were supplied."),
            (
                |rows| rows[1].3 = "1.001",
                "row 3 Amount must be below 10^15 with at most two decimal places.",
            ),
            (
                |rows| rows[0].4 = "1000000000000000",
                "row 2 Balance must be below 10^15 with at most two decimal places.",
            ),
            (
                |rows| rows[0].4 = "NaN",
                "row 2 has invalid Balance: 'NaN'.",
            ),
            (
                |rows| rows[1].3 = "statement.csv: Amount bad",
                "row 3 has invalid Amount: 'statement.csv: Amount bad'.",
            ),
            (
                |rows| rows[0].4 = "statement.csv: Balance bad",
                "row 2 has invalid Balance: 'statement.csv: Balance bad'.",
            ),
        ];
        for (edit, error) in cases {
            assert_eq!(refused(edit), format!("statement.csv: {error}"));
        }
    }

    #[test]
    fn one_account_and_currency_only() {
        let other_account = HEADER.to_owned()
            + "A,1,OPENING,2026-09-01,,,1.00,AUD\n"
            + "B,1,CLOSING,2026-09-01,,,1.00,AUD\n";
        let source = SourceSnapshot::new(Path::new("statement.csv"), other_account.into_bytes());
        assert_eq!(
            decimal::with_precision(40, || review(&source, "AUD", &Stated::default())
                .map(|_| ()))
            .unwrap_err(),
            "statement.csv: row 3 is for a second account; a statement must be for one account, so tie out each account separately."
        );
        let source = SourceSnapshot::new(
            Path::new("statement.csv"),
            (HEADER.to_owned() + "A,1,OPENING,2026-09-01,,,1.00,NZD\n").into_bytes(),
        );
        assert_eq!(
            decimal::with_precision(40, || review(&source, "AUD", &Stated::default())
                .map(|_| ()))
            .unwrap_err(),
            "statement.csv: row 2 is not in the declared --currency 'AUD'."
        );
        assert_eq!(
            statement_tie_out(Path::new("missing.csv"), "aud", None, None, None).unwrap_err(),
            "Declare a three-letter currency, such as AUD."
        );
    }

    #[test]
    fn stated_opening_and_closing_balances_must_match_the_statement() {
        let (result, _) = run_stated(&TIES, Some("1,000.00"), Some("800")).unwrap();
        assert!(result.at("status").is_str("PASS"), "{:?}", codes(&result));
        let mut rows = TIES;
        rows[1].4 = "751.00"; // a running break between the 2 stated ones
        let (result, _) = run_stated(&rows, Some("999.99"), Some("800.01")).unwrap();
        assert!(result.at("status").is_str("REVIEW"));
        assert_eq!(
            codes(&result),
            [
                ("STATEMENT_STATED_OPENING_BREAK".into(), "0.01".into()),
                ("STATEMENT_RUNNING_BREAK".into(), "1.00".into()),
                ("STATEMENT_RUNNING_BREAK".into(), "-1.00".into()),
                ("STATEMENT_STATED_CLOSING_BREAK".into(), "-0.01".into()),
            ]
        );
        let findings = result.at("findings").as_array().unwrap();
        let text = |f: &Json, key| f.at(key).as_pystr().unwrap().to_utf8().unwrap();
        assert_eq!(
            text(&findings[0], "reason"),
            "The statement opens at 1000.00, but --opening states 999.99."
        );
        assert_eq!(findings[0].at("row").as_plain_int(), Some(&2.into()));
        assert_eq!(text(&findings[0], "expected"), "999.99");
        assert_eq!(
            text(&findings[3], "reason"),
            "The statement closes at 800.00, but --closing states 800.01."
        );
        assert_eq!(findings[3].at("row").as_plain_int(), Some(&8.into()));
        assert_eq!(text(&findings[3], "stated"), "800.00");
    }

    #[test]
    fn negative_zero_and_malformed_stated_balances_are_refused() {
        let flag = |name: &str| {
            format!(
                "{name} must be an amount below 10^15 with at most two decimal places, such as 1000.00 or -25.50, and not a negative zero."
            )
        };
        for raw in [
            "-0",
            "-0.00",
            " -$0.00",
            "1.234",
            "abc",
            "",
            "1000000000000000",
        ] {
            let error = run_stated(&TIES, Some(raw), None).map(|_| ()).unwrap_err();
            assert_eq!(error, flag("--opening"), "{raw:?}");
            let error = run_stated(&TIES, None, Some(raw)).map(|_| ()).unwrap_err();
            assert_eq!(error, flag("--closing"), "{raw:?}");
        }
        assert_eq!(
            refused(|rows| rows[1].3 = "-0.00"),
            "statement.csv: row 3 Amount is a negative zero; give it as 0.00."
        );
        assert_eq!(
            refused(|rows| rows[0].4 = "-$0"),
            "statement.csv: row 2 Balance is a negative zero; give it as 0.00."
        );
        let zero = [
            ("1", "OPENING", "2026-09-01", "", "0.00"),
            ("1", "LINE", "2026-09-02", "0.00", "0"),
            ("1", "CLOSING", "2026-09-30", "", "0.00"),
        ];
        let (result, _) = run_stated(&zero, Some("0"), Some("0.00")).unwrap();
        assert!(result.at("status").is_str("PASS"), "{:?}", codes(&result));
    }

    fn line(description: &str, amount: &str) -> Row {
        Row {
            number: 2,
            page: 1,
            kind: "LINE".into(),
            date: Date {
                year: 2026,
                month: 1,
                day: 5,
            },
            description: description.into(),
            amount: Some(Decimal::parse(amount).unwrap()),
            balance: Decimal::parse("0").unwrap(),
        }
    }

    #[test]
    fn the_xero_csv_holds_each_line_and_no_balance() {
        let (_, rows) = run_stated(&TIES, None, None).unwrap();
        assert_eq!(
            String::from_utf8(xero_csv(&rows).unwrap().unwrap()).unwrap(),
            "Date,Amount,Description\r\n02/09/2026,-250.00,Item\r\n03/09/2026,100.50,Item\r\n20/09/2026,-50.50,Item\r\n"
        );
        let rows = [
            line("=HYPERLINK(\"x\")", "-1.5"),
            line("Fee, monthly", "12"),
        ];
        assert_eq!(
            String::from_utf8(xero_csv(&rows).unwrap().unwrap()).unwrap(),
            "Date,Amount,Description\r\n05/01/2026,-1.50,\"'=HYPERLINK(\"\"x\"\")\"\r\n05/01/2026,12.00,\"Fee, monthly\"\r\n"
        );
    }

    #[test]
    fn a_statement_with_no_lines_is_not_written_for_xero() {
        assert_eq!(xero_csv(&[]).unwrap(), None);
    }

    #[test]
    fn a_statement_too_long_for_one_xero_import_is_refused() {
        let rows: Vec<_> = (0..XERO_ROWS).map(|_| line("Item", "1.00")).collect();
        assert!(xero_csv(&rows[1..]).is_ok());
        assert_eq!(
            xero_csv(&rows).unwrap_err(),
            "The statement has 100000 lines, and Xero imports at most 100000 rows including the header; tie out and write it in shorter statements."
        );
    }
}
