// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Deterministic close schedule tie-out validator and statement-vs-ledger
//! bank reconciliation prep, computed in exact integer cents.

use crate::{
    Result, audit_log,
    health_check::{CsvTable, parse_cents},
    isodate::{self, Date},
    pyjson::Json,
};
use std::{collections::BTreeMap, path::Path};

const SCHEDULE_TYPES: [&str; 5] = [
    "prepaid_expenses",
    "accruals",
    "deferred_revenue",
    "fixed_assets",
    "lease_rollforward",
];

pub fn schedule_tieout(schedule_path: &Path, tb_path: &Path) -> Result<Json> {
    let tb = CsvTable::load(
        tb_path,
        &["AccountCode", "ClosingBalance"],
        "trial balance CSV",
    )?;
    let mut tb_map: BTreeMap<String, i128> = BTreeMap::new();
    for row in tb.rows() {
        let code = tb.cell(row, "AccountCode").to_string();
        let bal = parse_cents(tb.cell(row, "ClosingBalance"), "TB ClosingBalance")?;
        if tb_map.insert(code.clone(), bal).is_some() {
            return Err(format!("duplicate trial balance account code '{code}'"));
        }
    }
    tieout_rows(schedule_path, &tb_map)
}

fn build_tieout_item(
    row_num: usize,
    fields: [&str; 6],
    tb_map: &BTreeMap<String, i128>,
) -> Result<(Json, bool)> {
    let [stype, code, s_open, s_add, s_rel, s_close] = fields;
    if !SCHEDULE_TYPES.contains(&stype) {
        return Err(format!(
            "schedule CSV row {row_num}: unsupported ScheduleType '{stype}'"
        ));
    }
    let opening = parse_cents(s_open, "schedule OpeningBalance")?;
    let additions = parse_cents(s_add, "schedule Additions")?;
    let release = parse_cents(s_rel, "schedule Release")?;
    let closing = parse_cents(s_close, "schedule ClosingBalance")?;
    let expected_closing = opening + additions - release;
    let rf_var = closing - expected_closing;
    let tb_closing = *tb_map.get(code).ok_or_else(|| {
        format!("schedule CSV row {row_num}: account '{code}' missing from trial balance")
    })?;
    let tb_var = closing - tb_closing;
    let has_var = rf_var != 0 || tb_var != 0;
    let item = Json::object([
        ("schedule_type", Json::str(stype)),
        ("account_code", Json::str(code)),
        (
            "opaque_ref",
            Json::str(&audit_log::hash_ref("sch", &format!("{stype}:{code}"))),
        ),
        ("opening_cents", Json::int(opening as i64)),
        ("additions_cents", Json::int(additions as i64)),
        ("release_cents", Json::int(release as i64)),
        ("expected_closing_cents", Json::int(expected_closing as i64)),
        ("schedule_closing_cents", Json::int(closing as i64)),
        ("tb_closing_cents", Json::int(tb_closing as i64)),
        ("rollforward_variance_cents", Json::int(rf_var as i64)),
        ("tb_variance_cents", Json::int(tb_var as i64)),
        (
            "status",
            Json::str(if has_var { "VARIANCE" } else { "PASS" }),
        ),
    ]);
    Ok((item, has_var))
}

fn tieout_rows(schedule_path: &Path, tb_map: &BTreeMap<String, i128>) -> Result<Json> {
    const REQ: [&str; 6] = [
        "ScheduleType",
        "AccountCode",
        "OpeningBalance",
        "Additions",
        "Release",
        "ClosingBalance",
    ];
    let table = CsvTable::load(schedule_path, &REQ, "schedule CSV")?;
    let mut items = Vec::new();
    let mut variances = 0i64;
    for (idx, row) in table.rows().iter().enumerate() {
        let fields = REQ.map(|name| table.cell(row, name));
        let (item, has_var) = build_tieout_item(idx + 2, fields, tb_map)?;
        if has_var {
            variances += 1;
        }
        items.push(item);
    }
    let status = if variances == 0 { "PASS" } else { "REVIEW" };
    Ok(Json::object([
        ("status", Json::str(status)),
        ("variances_count", Json::int(variances)),
        ("items", Json::Array(items)),
    ]))
}

#[derive(Clone, Debug)]
struct BankLine {
    row_num: usize,
    date: Date,
    reference: String,
    amount_cents: i128,
}

fn load_bank_lines(path: &Path, label: &str) -> Result<Vec<BankLine>> {
    let table = CsvTable::load(path, &["Date", "Reference", "Amount"], label)?;
    let mut out = Vec::with_capacity(table.rows().len());
    for (idx, row) in table.rows().iter().enumerate() {
        let row_num = idx + 2;
        let date = isodate::date_fromisoformat(table.cell(row, "Date"))
            .ok_or_else(|| format!("{label} row {row_num}: invalid ISO date"))?;
        let amount_cents = parse_cents(table.cell(row, "Amount"), label)?;
        out.push(BankLine {
            row_num,
            date,
            reference: table.cell(row, "Reference").to_string(),
            amount_cents,
        });
    }
    Ok(out)
}

fn line_to_json(prefix: &str, line: &BankLine) -> Json {
    Json::object([
        (
            "opaque_ref",
            Json::str(&audit_log::hash_ref(
                prefix,
                &format!("{}:{}:{}", line.row_num, line.date.iso(), line.amount_cents),
            )),
        ),
        ("date", Json::str(&line.date.iso())),
        ("amount_cents", Json::int(line.amount_cents as i64)),
    ])
}

pub struct BankPrepInput<'a> {
    pub statement_path: &'a Path,
    pub ledger_path: &'a Path,
    pub opening_statement_cents: i128,
    pub closing_statement_cents: i128,
    pub opening_ledger_cents: i128,
    pub closing_ledger_cents: i128,
}

fn match_lines(stmt: &[BankLine], led: &[BankLine]) -> (Vec<bool>, Vec<bool>, Vec<(usize, usize)>) {
    let mut stmt_used = vec![false; stmt.len()];
    let mut led_used = vec![false; led.len()];
    let mut matched = Vec::new();
    for (si, s) in stmt.iter().enumerate() {
        if s.reference.is_empty() {
            continue;
        }
        if let Some((li, _)) = led.iter().enumerate().find(|(li, l)| {
            !led_used[*li] && l.amount_cents == s.amount_cents && l.reference == s.reference
        }) {
            stmt_used[si] = true;
            led_used[li] = true;
            matched.push((si, li));
        }
    }
    for (si, s) in stmt.iter().enumerate() {
        if stmt_used[si] {
            continue;
        }
        if let Some((li, _)) = led
            .iter()
            .enumerate()
            .find(|(li, l)| !led_used[*li] && l.amount_cents == s.amount_cents && l.date == s.date)
        {
            stmt_used[si] = true;
            led_used[li] = true;
            matched.push((si, li));
        }
    }
    (stmt_used, led_used, matched)
}

fn unmatched<'a>(lines: &'a [BankLine], used: &[bool]) -> Vec<&'a BankLine> {
    lines
        .iter()
        .enumerate()
        .filter(|(i, _)| !used[*i])
        .map(|(_, l)| l)
        .collect()
}

pub fn bank_prep(input: &BankPrepInput<'_>) -> Result<Json> {
    let stmt = load_bank_lines(input.statement_path, "bank statement CSV")?;
    let led = load_bank_lines(input.ledger_path, "bank ledger CSV")?;
    let stmt_eq_var = (input.opening_statement_cents
        + stmt.iter().map(|l| l.amount_cents).sum::<i128>())
        - input.closing_statement_cents;
    let led_eq_var = (input.opening_ledger_cents
        + led.iter().map(|l| l.amount_cents).sum::<i128>())
        - input.closing_ledger_cents;
    let (stmt_used, led_used, matched) = match_lines(&stmt, &led);
    let timing = unmatched(&led, &led_used);
    let stmt_only = unmatched(&stmt, &stmt_used);
    let timing_sum: i128 = timing.iter().map(|l| l.amount_cents).sum();
    let stmt_only_sum: i128 = stmt_only.iter().map(|s| s.amount_cents).sum();
    let unexplained =
        (input.closing_statement_cents + timing_sum) - (input.closing_ledger_cents + stmt_only_sum);
    let (status, signoff_allowed) = if stmt_eq_var != 0 || led_eq_var != 0 || unexplained != 0 {
        ("BLOCKED", false)
    } else if !stmt_only.is_empty() {
        ("REVIEW", false)
    } else {
        ("PASS", true)
    };
    Ok(Json::object([
        ("status", Json::str(status)),
        ("signoff_allowed", Json::Bool(signoff_allowed)),
        (
            "statement_equation_variance_cents",
            Json::int(stmt_eq_var as i64),
        ),
        (
            "ledger_equation_variance_cents",
            Json::int(led_eq_var as i64),
        ),
        ("matched_count", Json::int(matched.len() as i64)),
        ("timing_differences_cents", Json::int(timing_sum as i64)),
        ("statement_only_cents", Json::int(stmt_only_sum as i64)),
        (
            "unexplained_difference_cents",
            Json::int(unexplained as i64),
        ),
        (
            "timing_differences",
            Json::Array(timing.iter().map(|l| line_to_json("tim", l)).collect()),
        ),
        (
            "statement_only",
            Json::Array(stmt_only.iter().map(|l| line_to_json("stm", l)).collect()),
        ),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::fs;

    #[test]
    fn schedule_tieout_passes_and_flags_variances() {
        let dir = TempDir::new();
        let tb = dir.join("tb.csv");
        fs::write(&tb, "AccountCode,ClosingBalance\n130,900.00\n240,500.00\n").unwrap();
        let sch = dir.join("schedule.csv");
        fs::write(
            &sch,
            "ScheduleType,AccountCode,OpeningBalance,Additions,Release,ClosingBalance\n\
             prepaid_expenses,130,1000.00,200.00,300.00,900.00\n\
             accruals,240,400.00,100.00,0.00,500.00\n",
        )
        .unwrap();
        let ok = schedule_tieout(&sch, &tb).unwrap();
        assert!(ok.at("status").is_str("PASS"));
        assert_eq!(ok.at("variances_count").as_plain_int(), Some(&0.into()));

        let bad_sch = dir.join("bad_schedule.csv");
        fs::write(
            &bad_sch,
            "ScheduleType,AccountCode,OpeningBalance,Additions,Release,ClosingBalance\n\
             deferred_revenue,130,1000.00,200.00,300.00,950.00\n",
        )
        .unwrap();
        let rev = schedule_tieout(&bad_sch, &tb).unwrap();
        assert!(rev.at("status").is_str("REVIEW"));
        assert_eq!(rev.at("variances_count").as_plain_int(), Some(&1.into()));

        let unknown = dir.join("unk.csv");
        fs::write(
            &unknown,
            "ScheduleType,AccountCode,OpeningBalance,Additions,Release,ClosingBalance\n\
             bogus,130,0.00,0.00,0.00,0.00\n",
        )
        .unwrap();
        assert!(schedule_tieout(&unknown, &tb).is_err());

        let missing_acc = dir.join("miss.csv");
        fs::write(
            &missing_acc,
            "ScheduleType,AccountCode,OpeningBalance,Additions,Release,ClosingBalance\n\
             fixed_assets,999,0.00,0.00,0.00,0.00\n",
        )
        .unwrap();
        assert!(schedule_tieout(&missing_acc, &tb).is_err());
        let dup_tb = dir.join("dup_tb.csv");
        fs::write(&dup_tb, "AccountCode,ClosingBalance\n130,1.00\n130,2.00\n").unwrap();
        assert!(schedule_tieout(&sch, &dup_tb).is_err());
    }

    #[test]
    fn bank_prep_matches_timing_and_flags_review_or_blocked() {
        let dir = TempDir::new();
        let stmt = dir.join("stmt.csv");
        fs::write(
            &stmt,
            "Date,Reference,Amount\n2026-10-01,DEP1,500.00\n2026-10-02,,-100.00\n",
        )
        .unwrap();
        let stmt2 = dir.join("stmt2.csv");
        fs::write(&stmt2, "Date,Reference,Amount\n2026-10-01,DEP1,500.00\n2026-10-02,,-100.00\n2026-10-04,FEE,-15.00\n").unwrap();
        let led = dir.join("led.csv");
        fs::write(&led, "Date,Reference,Amount\n2026-10-01,DEP1,500.00\n2026-10-02,,-100.00\n2026-10-03,CHQ9,-50.00\n").unwrap();
        let run = |s: &Path, close_s: i128| {
            bank_prep(&BankPrepInput {
                statement_path: s,
                ledger_path: &led,
                opening_statement_cents: 100_000,
                closing_statement_cents: close_s,
                opening_ledger_cents: 100_000,
                closing_ledger_cents: 135_000,
            })
            .unwrap()
        };
        let pass = run(&stmt, 140_000);
        assert!(
            pass.at("status").is_str("PASS") && pass.at("signoff_allowed").as_bool() == Some(true)
        );
        assert_eq!(
            pass.at("timing_differences_cents").as_plain_int(),
            Some(&(-5000).into())
        );
        assert_eq!(
            pass.at("unexplained_difference_cents").as_plain_int(),
            Some(&0.into())
        );
        let review = run(&stmt2, 138_500);
        assert!(
            review.at("status").is_str("REVIEW")
                && review.at("signoff_allowed").as_bool() == Some(false)
        );
        let blocked = run(&stmt, 140_100);
        assert!(
            blocked.at("status").is_str("BLOCKED")
                && blocked.at("signoff_allowed").as_bool() == Some(false)
        );
        let bad_date = dir.join("bad_date.csv");
        fs::write(&bad_date, "Date,Reference,Amount\nbad,R1,1.00\n").unwrap();
        assert!(load_bank_lines(&bad_date, "bad").is_err());
    }
}
