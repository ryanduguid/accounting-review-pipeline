// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Deterministic close schedule tie-out validator and statement-vs-ledger
//! bank reconciliation prep, computed in exact integer cents with arbitrary-precision
//! JSON integer output (`BigInt`).

use crate::{
    Result, audit_log,
    health_check::{CsvTable, XERO_TB_V1_MARKERS, load_xero_tb_v1_rows, parse_cents_strict},
    isodate::{self, Date},
    pyjson::Json,
};
use num_bigint::BigInt;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

fn bigint(v: i128) -> Json {
    Json::Int(BigInt::from(v))
}

fn add_i128(a: i128, b: i128, ctx: &str) -> Result<i128> {
    a.checked_add(b)
        .ok_or_else(|| format!("{ctx}: integer overflow"))
}

fn sub_i128(a: i128, b: i128, ctx: &str) -> Result<i128> {
    a.checked_sub(b)
        .ok_or_else(|| format!("{ctx}: integer overflow"))
}

fn neg_i128(a: i128, ctx: &str) -> Result<i128> {
    a.checked_neg()
        .ok_or_else(|| format!("{ctx}: integer overflow"))
}

fn sum_i128(iter: impl IntoIterator<Item = i128>, ctx: &str) -> Result<i128> {
    iter.into_iter()
        .try_fold(0i128, |acc, v| add_i128(acc, v, ctx))
}

fn is_credit_normal(stype: &str) -> bool {
    matches!(stype, "accruals" | "deferred_revenue" | "lease_rollforward")
}

fn expected_closing_cents(
    stype: &str,
    row_num: usize,
    table: &CsvTable,
    row: &[String],
) -> Result<i128> {
    let opening = parse_cents_strict(table.cell(row, "OpeningBalance"), "schedule OpeningBalance")?;
    match stype {
        "prepaid_expenses" | "accruals" | "deferred_revenue" => {
            let additions = parse_cents_strict(table.cell(row, "Additions"), "schedule Additions")?;
            let release = parse_cents_strict(table.cell(row, "Release"), "schedule Release")?;
            sub_i128(add_i128(opening, additions, stype)?, release, stype)
        }
        "fixed_assets" => {
            let additions = parse_cents_strict(table.cell(row, "Additions"), "schedule Additions")?;
            let disposals = parse_cents_strict(table.cell(row, "Disposals"), "schedule Disposals")?;
            let depreciation =
                parse_cents_strict(table.cell(row, "Depreciation"), "schedule Depreciation")?;
            let after_add = add_i128(opening, additions, stype)?;
            sub_i128(sub_i128(after_add, disposals, stype)?, depreciation, stype)
        }
        "lease_rollforward" => {
            let interest = parse_cents_strict(
                table.cell(row, "InterestAccretion"),
                "schedule InterestAccretion",
            )?;
            let mods =
                parse_cents_strict(table.cell(row, "Modifications"), "schedule Modifications")?;
            let payments =
                parse_cents_strict(table.cell(row, "LeasePayments"), "schedule LeasePayments")?;
            let after_int = add_i128(opening, interest, stype)?;
            sub_i128(add_i128(after_int, mods, stype)?, payments, stype)
        }
        _ => Err(format!(
            "schedule CSV row {row_num}: unsupported ScheduleType '{stype}'"
        )),
    }
}

fn build_tieout_item(
    key: &[u8],
    row_num: usize,
    table: &CsvTable,
    row: &[String],
    tb_map: &BTreeMap<String, i128>,
) -> Result<(Json, bool)> {
    let stype = table.cell(row, "ScheduleType");
    let code = table.cell(row, "AccountCode");
    let opening = parse_cents_strict(table.cell(row, "OpeningBalance"), "schedule OpeningBalance")?;
    let closing = parse_cents_strict(table.cell(row, "ClosingBalance"), "schedule ClosingBalance")?;
    let expected = expected_closing_cents(stype, row_num, table, row)?;
    let rf_var = sub_i128(closing, expected, "rollforward variance")?;
    let tb_closing = *tb_map.get(code).ok_or_else(|| {
        format!("schedule CSV row {row_num}: account '{code}' missing from trial balance")
    })?;
    let credit_normal = is_credit_normal(stype);
    let expected_tb = if credit_normal {
        neg_i128(closing, "expected TB closing")?
    } else {
        closing
    };
    let tb_var = sub_i128(expected_tb, tb_closing, "TB variance")?;
    let has_var = rf_var != 0 || tb_var != 0;
    let item = Json::object([
        ("schedule_type", Json::str(stype)),
        ("account_code", Json::str(code)),
        (
            "normal_balance",
            Json::str(if credit_normal { "credit" } else { "debit" }),
        ),
        (
            "opaque_ref",
            Json::str(&audit_log::hash_ref(key, "sch", &format!("{stype}:{code}"))),
        ),
        ("opening_cents", bigint(opening)),
        ("expected_closing_cents", bigint(expected)),
        ("schedule_closing_cents", bigint(closing)),
        ("tb_closing_cents", bigint(tb_closing)),
        ("rollforward_variance_cents", bigint(rf_var)),
        ("tb_variance_cents", bigint(tb_var)),
        (
            "status",
            Json::str(if has_var { "VARIANCE" } else { "PASS" }),
        ),
    ]);
    Ok((item, has_var))
}

fn load_tb_map(tb_path: &Path) -> Result<BTreeMap<String, i128>> {
    let legacy = ["AccountCode", "ClosingBalance"];
    let (tb, is_v1) = CsvTable::load_with_exact_alt(
        tb_path,
        &legacy,
        &crate::loader::TB_COLUMNS,
        &XERO_TB_V1_MARKERS,
        "trial balance CSV",
    )?;
    let mut tb_map = BTreeMap::new();
    if is_v1 {
        for row in load_xero_tb_v1_rows(&tb)? {
            tb_map.insert(row.code.to_string(), row.closing);
        }
    } else {
        for (_, row) in tb.rows() {
            let code = tb.cell(row, "AccountCode").to_string();
            let bal = parse_cents_strict(tb.cell(row, "ClosingBalance"), "TB ClosingBalance")?;
            if tb_map.insert(code.clone(), bal).is_some() {
                return Err(format!("duplicate trial balance account code '{code}'"));
            }
        }
    }
    Ok(tb_map)
}

pub fn schedule_tieout(
    schedule_path: &Path,
    tb_path: &Path,
    hash_key: Option<&[u8]>,
) -> Result<Json> {
    let owned_key;
    let key: &[u8] = match hash_key {
        Some(k) => k,
        None => {
            owned_key = audit_log::ephemeral_hash_key()?;
            &owned_key
        }
    };
    let tb_map = load_tb_map(tb_path)?;
    const BASE_REQ: [&str; 4] = [
        "ScheduleType",
        "AccountCode",
        "OpeningBalance",
        "ClosingBalance",
    ];
    let table = CsvTable::load(schedule_path, &BASE_REQ, "schedule CSV")?;
    if table.rows().is_empty() {
        return Err("schedule CSV contains no data rows".into());
    }
    let mut seen_accounts = BTreeSet::new();
    let mut items = Vec::with_capacity(table.rows().len());
    let mut variances = 0i64;
    for (row_num, row) in table.rows() {
        let code = table.cell(row, "AccountCode");
        if !seen_accounts.insert(code.to_string()) {
            return Err(format!(
                "schedule CSV row {row_num}: duplicate AccountCode '{code}'"
            ));
        }
        let (item, has_var) = build_tieout_item(key, *row_num, &table, row, &tb_map)?;
        if has_var {
            variances += 1;
        }
        items.push(item);
    }
    Ok(Json::object([
        (
            "status",
            Json::str(if variances == 0 { "PASS" } else { "REVIEW" }),
        ),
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
    for (row_num, row) in table.rows() {
        let date = isodate::date_fromisoformat(table.cell(row, "Date"))
            .ok_or_else(|| format!("{label} row {row_num}: invalid ISO date"))?;
        let amount_cents = parse_cents_strict(table.cell(row, "Amount"), label)?;
        out.push(BankLine {
            row_num: *row_num,
            date,
            reference: table.cell(row, "Reference").to_string(),
            amount_cents,
        });
    }
    Ok(out)
}

fn line_to_json(key: &[u8], prefix: &str, line: &BankLine) -> Json {
    Json::object([
        (
            "opaque_ref",
            Json::str(&audit_log::hash_ref(
                key,
                prefix,
                &format!("{}:{}:{}", line.row_num, line.date.iso(), line.amount_cents),
            )),
        ),
        ("date", Json::str(&line.date.iso())),
        ("amount_cents", bigint(line.amount_cents)),
    ])
}

pub struct BankPrepInput<'a> {
    pub statement_path: &'a Path,
    pub ledger_path: &'a Path,
    pub opening_statement_cents: i128,
    pub closing_statement_cents: i128,
    pub opening_ledger_cents: i128,
    pub closing_ledger_cents: i128,
    pub hash_key: Option<&'a [u8]>,
}

fn match_lines(stmt: &[BankLine], led: &[BankLine]) -> (Vec<bool>, Vec<bool>, Vec<(usize, usize)>) {
    // For short statements, scanning costs less than indexing a large ledger.
    if stmt.len() <= 8 {
        scan_matches(stmt, led)
    } else {
        indexed_matches(stmt, led)
    }
}

fn scan_matches(
    stmt: &[BankLine],
    led: &[BankLine],
) -> (Vec<bool>, Vec<bool>, Vec<(usize, usize)>) {
    let mut stmt_used = vec![false; stmt.len()];
    let mut led_used = vec![false; led.len()];
    let mut matched = Vec::new();
    // Pass 1: exact (amount, non-empty reference)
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
    // Pass 2: exact (amount, date) only when at least 1 side has an empty reference
    for (si, s) in stmt.iter().enumerate() {
        if stmt_used[si] {
            continue;
        }
        if let Some((li, _)) = led.iter().enumerate().find(|(li, l)| {
            !led_used[*li]
                && l.amount_cents == s.amount_cents
                && l.date == s.date
                && (s.reference.is_empty() || l.reference.is_empty())
        }) {
            stmt_used[si] = true;
            led_used[li] = true;
            matched.push((si, li));
        }
    }
    (stmt_used, led_used, matched)
}

fn reference_index(led: &[BankLine]) -> BTreeMap<(i128, &str), Vec<usize>> {
    // Push in reverse so popping always takes the earliest eligible ledger row.
    let mut by_reference: BTreeMap<_, Vec<usize>> = BTreeMap::new();
    for (li, l) in led.iter().enumerate().rev() {
        if !l.reference.is_empty() {
            let key = (l.amount_cents, l.reference.as_str());
            by_reference.entry(key).or_default().push(li);
        }
    }
    by_reference
}

fn indexed_matches(
    stmt: &[BankLine],
    led: &[BankLine],
) -> (Vec<bool>, Vec<bool>, Vec<(usize, usize)>) {
    let mut stmt_used = vec![false; stmt.len()];
    let mut led_used = vec![false; led.len()];
    let mut matched = Vec::new();
    let max_matches = stmt.len().min(led.len());
    if max_matches == 0 {
        return (stmt_used, led_used, matched);
    }
    let mut by_reference = reference_index(led);
    for (si, s) in stmt.iter().enumerate() {
        let key = (s.amount_cents, s.reference.as_str());
        if let Some(li) = by_reference.get_mut(&key).and_then(Vec::pop) {
            stmt_used[si] = true;
            led_used[li] = true;
            matched.push((si, li));
        }
    }
    if matched.len() == max_matches {
        return (stmt_used, led_used, matched);
    }
    drop(by_reference);

    // Only unmatched rows qualify. Blank ledger references are in both lists,
    // so skip any rows already taken through the other list.
    let mut by_date: BTreeMap<_, (Vec<usize>, Vec<usize>)> = BTreeMap::new();
    for (li, l) in led.iter().enumerate().rev() {
        if !led_used[li] {
            let (all, blank) = by_date.entry((l.amount_cents, l.date)).or_default();
            all.push(li);
            if l.reference.is_empty() {
                blank.push(li);
            }
        }
    }
    for (si, s) in stmt.iter().enumerate() {
        if stmt_used[si] {
            continue;
        }
        let Some((all, blank)) = by_date.get_mut(&(s.amount_cents, s.date)) else {
            continue;
        };
        let rows = if s.reference.is_empty() { all } else { blank };
        while let Some(li) = rows.pop() {
            if led_used[li] {
                continue;
            }
            stmt_used[si] = true;
            led_used[li] = true;
            matched.push((si, li));
            break;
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

struct BankMetrics {
    opening_diff: i128,
    stmt_eq_var: i128,
    led_eq_var: i128,
    timing_sum: i128,
    stmt_only_sum: i128,
    unexplained: i128,
}

fn compute_bank_metrics(
    input: &BankPrepInput<'_>,
    stmt: &[BankLine],
    led: &[BankLine],
    timing: &[&BankLine],
    stmt_only: &[&BankLine],
) -> Result<BankMetrics> {
    let stmt_sum = sum_i128(stmt.iter().map(|l| l.amount_cents), "statement sum")?;
    let led_sum = sum_i128(led.iter().map(|l| l.amount_cents), "ledger sum")?;
    let stmt_exp = add_i128(input.opening_statement_cents, stmt_sum, "statement eq")?;
    let stmt_eq_var = sub_i128(stmt_exp, input.closing_statement_cents, "statement eq")?;
    let led_exp = add_i128(input.opening_ledger_cents, led_sum, "ledger eq")?;
    let led_eq_var = sub_i128(led_exp, input.closing_ledger_cents, "ledger eq")?;
    let opening_diff = sub_i128(
        input.opening_statement_cents,
        input.opening_ledger_cents,
        "opening diff",
    )?;
    let timing_sum = sum_i128(timing.iter().map(|l| l.amount_cents), "timing sum")?;
    let stmt_only_sum = sum_i128(stmt_only.iter().map(|s| s.amount_cents), "stmt_only sum")?;
    let lhs = add_i128(input.closing_statement_cents, timing_sum, "unexplained lhs")?;
    let rhs_base = add_i128(input.closing_ledger_cents, stmt_only_sum, "unexplained rhs")?;
    let rhs = add_i128(rhs_base, opening_diff, "unexplained rhs")?;
    let unexplained = sub_i128(lhs, rhs, "unexplained diff")?;
    Ok(BankMetrics {
        opening_diff,
        stmt_eq_var,
        led_eq_var,
        timing_sum,
        stmt_only_sum,
        unexplained,
    })
}

pub fn bank_prep(input: &BankPrepInput<'_>) -> Result<Json> {
    let owned_key;
    let key: &[u8] = match input.hash_key {
        Some(k) => k,
        None => {
            owned_key = audit_log::ephemeral_hash_key()?;
            &owned_key
        }
    };
    let stmt = load_bank_lines(input.statement_path, "bank statement CSV")?;
    let led = load_bank_lines(input.ledger_path, "bank ledger CSV")?;
    let (stmt_used, led_used, matched) = match_lines(&stmt, &led);
    let timing = unmatched(&led, &led_used);
    let stmt_only = unmatched(&stmt, &stmt_used);
    let m = compute_bank_metrics(input, &stmt, &led, &timing, &stmt_only)?;
    let (status, signoff_allowed) = if m.stmt_eq_var != 0 || m.led_eq_var != 0 || m.unexplained != 0
    {
        ("BLOCKED", false)
    } else if !stmt_only.is_empty() || m.opening_diff != 0 {
        // The unexplained difference leaves out the opening one, so it is checked here.
        ("REVIEW", false)
    } else {
        ("PASS", true)
    };
    Ok(Json::object([
        ("status", Json::str(status)),
        ("signoff_allowed", Json::Bool(signoff_allowed)),
        (
            "opening_reconciling_difference_cents",
            bigint(m.opening_diff),
        ),
        ("statement_equation_variance_cents", bigint(m.stmt_eq_var)),
        ("ledger_equation_variance_cents", bigint(m.led_eq_var)),
        ("matched_count", Json::int(matched.len() as i64)),
        ("timing_differences_cents", bigint(m.timing_sum)),
        ("statement_only_cents", bigint(m.stmt_only_sum)),
        ("unexplained_difference_cents", bigint(m.unexplained)),
        (
            "timing_differences",
            Json::Array(timing.iter().map(|l| line_to_json(key, "tim", l)).collect()),
        ),
        (
            "statement_only",
            Json::Array(
                stmt_only
                    .iter()
                    .map(|l| line_to_json(key, "stm", l))
                    .collect(),
            ),
        ),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::fs;

    #[test]
    fn schedule_tieout_models_all_five_schedule_types_and_large_cents() {
        let dir = TempDir::new();
        let tb = dir.join("tb.csv");
        // Debit-normal (130, 150) positive; credit-normal (240, 250, 260) negative in TB
        fs::write(&tb, "AccountCode,ClosingBalance\n130,900.00\n150,7500.00\n240,-500.00\n250,-300.00\n260,-9500.00\n").unwrap();
        let sch = dir.join("schedule.csv");
        fs::write(
            &sch,
            "ScheduleType,AccountCode,OpeningBalance,Additions,Release,Disposals,Depreciation,InterestAccretion,Modifications,LeasePayments,ClosingBalance\n\
             prepaid_expenses,130,1000.00,200.00,300.00,0.00,0.00,0.00,0.00,0.00,900.00\n\
             fixed_assets,150,8000.00,1000.00,0.00,500.00,1000.00,0.00,0.00,0.00,7500.00\n\
             accruals,240,400.00,100.00,0.00,0.00,0.00,0.00,0.00,0.00,500.00\n\
             deferred_revenue,250,500.00,0.00,200.00,0.00,0.00,0.00,0.00,0.00,300.00\n\
             lease_rollforward,260,10000.00,0.00,0.00,0.00,0.00,300.00,200.00,1000.00,9500.00\n",
        )
        .unwrap();
        let ok = schedule_tieout(&sch, &tb, Some(b"test-hash-key-material-32-bytes!")).unwrap();
        assert!(ok.at("status").is_str("PASS"));
        assert_eq!(ok.at("variances_count").as_plain_int(), Some(&0.into()));

        // Arbitrary-precision integer (> i64::MAX cents) does not truncate
        let big_tb = dir.join("big_tb.csv");
        fs::write(
            &big_tb,
            "AccountCode,ClosingBalance\n130,999999999999999.99\n",
        )
        .unwrap();
        let big_sch = dir.join("big_sch.csv");
        fs::write(&big_sch, "ScheduleType,AccountCode,OpeningBalance,Additions,Release,ClosingBalance\nprepaid_expenses,130,999999999999999.99,0.00,0.00,999999999999999.99\n").unwrap();
        assert!(
            schedule_tieout(&big_sch, &big_tb, None)
                .unwrap()
                .at("status")
                .is_str("PASS")
        );
        let ov_tb = dir.join("ov_tb.csv");
        fs::write(
            &ov_tb,
            "AccountCode,ClosingBalance\n130,1000000000000000.00\n",
        )
        .unwrap();
        assert!(schedule_tieout(&big_sch, &ov_tb, None).is_err());
    }

    #[test]
    fn schedule_tieout_flags_variances_and_rejects_duplicates_or_empty() {
        let dir = TempDir::new();
        let tb = dir.join("tb.csv");
        fs::write(&tb, "AccountCode,ClosingBalance\n130,900.00\n").unwrap();
        let bad_sch = dir.join("bad.csv");
        fs::write(&bad_sch, "ScheduleType,AccountCode,OpeningBalance,Additions,Release,ClosingBalance\nprepaid_expenses,130,1000.00,200.00,300.00,950.00\n").unwrap();
        assert!(
            schedule_tieout(&bad_sch, &tb, None)
                .unwrap()
                .at("status")
                .is_str("REVIEW")
        );
        let empty = dir.join("empty.csv");
        fs::write(
            &empty,
            "ScheduleType,AccountCode,OpeningBalance,Additions,Release,ClosingBalance\n",
        )
        .unwrap();
        assert!(schedule_tieout(&empty, &tb, None).is_err());
        let dup_acc = dir.join("dup.csv");
        fs::write(&dup_acc, "ScheduleType,AccountCode,OpeningBalance,Additions,Release,ClosingBalance\nprepaid_expenses,130,900.00,0.00,0.00,900.00\nprepaid_expenses,130,900.00,0.00,0.00,900.00\n").unwrap();
        assert!(schedule_tieout(&dup_acc, &tb, None).is_err());
        let unk = dir.join("unk.csv");
        fs::write(&unk, "ScheduleType,AccountCode,OpeningBalance,Additions,Release,ClosingBalance\nbogus,130,0.00,0.00,0.00,0.00\n").unwrap();
        assert!(schedule_tieout(&unk, &tb, None).is_err());
        let miss = dir.join("miss.csv");
        fs::write(&miss, "ScheduleType,AccountCode,OpeningBalance,Additions,Release,ClosingBalance\nprepaid_expenses,999,0.00,0.00,0.00,0.00\n").unwrap();
        assert!(schedule_tieout(&miss, &tb, None).is_err());
        let dup_tb = dir.join("dup_tb.csv");
        fs::write(&dup_tb, "AccountCode,ClosingBalance\n130,1.00\n130,2.00\n").unwrap();
        assert!(schedule_tieout(&bad_sch, &dup_tb, None).is_err());
    }

    #[test]
    fn bank_prep_needs_review_when_opening_balances_differ() {
        let dir = TempDir::new();
        let (stmt, led) = (dir.join("stmt.csv"), dir.join("led.csv"));
        fs::write(
            &stmt,
            "Date,Reference,Amount\n2026-10-01,DEP1,500.00\n2026-10-02,,-100.00\n",
        )
        .unwrap();
        fs::write(&led, "Date,Reference,Amount\n2026-10-01,DEP1,500.00\n2026-10-02,,-100.00\n2026-10-03,CHQ9,-50.00\n").unwrap();
        // The same lines each time, with an unpresented payment that may still pass.
        for (opening, closing, difference, status) in [
            (100_000, 140_000, 0, "PASS"),
            (102_000, 142_000, 2_000, "REVIEW"),
            (98_000, 138_000, -2_000, "REVIEW"),
        ] {
            let out = bank_prep(&BankPrepInput {
                statement_path: &stmt,
                ledger_path: &led,
                opening_statement_cents: opening,
                closing_statement_cents: closing,
                opening_ledger_cents: 100_000,
                closing_ledger_cents: 135_000,
                hash_key: Some(b"test-hash-key-material-32-bytes!"),
            })
            .unwrap();
            assert!(out.at("status").is_str(status), "{difference}: {out:?}");
            assert_eq!(out.at("signoff_allowed").as_bool(), Some(status == "PASS"));
            for (field, cents) in [
                ("opening_reconciling_difference_cents", difference),
                ("unexplained_difference_cents", 0),
            ] {
                assert_eq!(out.at(field).as_plain_int(), Some(&cents.into()));
            }
        }
        let blk = bank_prep(&BankPrepInput {
            statement_path: &stmt,
            ledger_path: &led,
            opening_statement_cents: 102_000,
            closing_statement_cents: 142_100,
            opening_ledger_cents: 100_000,
            closing_ledger_cents: 135_000,
            hash_key: None,
        })
        .unwrap();
        assert!(
            blk.at("status").is_str("BLOCKED")
                && blk.at("signoff_allowed").as_bool() == Some(false)
        );
    }

    #[test]
    fn bank_prep_refuses_ref_mismatch_bad_date_and_i128_overflow() {
        let dir = TempDir::new();
        let (stmt_ref, led_ref) = (dir.join("stmt_ref.csv"), dir.join("led_ref.csv"));
        fs::write(
            &stmt_ref,
            "Date,Reference,Amount\n2026-10-01,REF-A,100.00\n",
        )
        .unwrap();
        fs::write(&led_ref, "Date,Reference,Amount\n2026-10-01,REF-B,100.00\n").unwrap();
        let rev = bank_prep(&BankPrepInput {
            statement_path: &stmt_ref,
            ledger_path: &led_ref,
            opening_statement_cents: 0,
            closing_statement_cents: 10_000,
            opening_ledger_cents: 0,
            closing_ledger_cents: 10_000,
            hash_key: None,
        })
        .unwrap();
        assert!(
            rev.at("status").is_str("REVIEW")
                && rev.at("matched_count").as_plain_int() == Some(&0.into())
        );
        let bad_date = dir.join("bad_date.csv");
        fs::write(&bad_date, "Date,Reference,Amount\nbad,R1,1.00\n").unwrap();
        assert!(load_bank_lines(&bad_date, "bad").is_err());
        // Checked i128 overflow fails closed
        assert!(add_i128(i128::MAX, 1, "test").is_err());
        assert!(sub_i128(i128::MIN, 1, "test").is_err());
        assert!(neg_i128(i128::MIN, "test").is_err());
        assert!(
            bank_prep(&BankPrepInput {
                statement_path: &stmt_ref,
                ledger_path: &led_ref,
                opening_statement_cents: i128::MAX,
                closing_statement_cents: 0,
                opening_ledger_cents: 0,
                closing_ledger_cents: 0,
                hash_key: None,
            })
            .is_err()
        );
    }

    #[test]
    fn indexed_bank_matches_follow_both_passes_in_file_order() {
        let lines = |entries: [(&str, u32, i128); 8]| {
            entries.map(|(reference, day, amount_cents)| BankLine {
                row_num: 0,
                date: Date {
                    year: 2026,
                    month: 1,
                    day,
                },
                reference: reference.to_owned(),
                amount_cents,
            })
        };
        let stmt = lines([
            ("", 1, 1),
            ("A", 2, 1),
            ("B", 1, 1),
            ("", 1, 1),
            ("A", 1, 1),
            ("C", 1, 1),
            ("", 2, -1),
            ("", 1, 1),
        ]);
        let led = lines([
            ("A", 1, 1),
            ("", 1, 1),
            ("X", 1, 1),
            ("", 1, 1),
            ("A", 2, 1),
            ("", 2, -1),
            ("Y", 1, 1),
            ("", 2, 1),
        ]);
        for n in 0..=stmt.len() {
            for m in 0..=led.len() {
                assert_eq!(
                    indexed_matches(&stmt[..n], &led[..m]),
                    scan_matches(&stmt[..n], &led[..m]),
                    "{n}/{m}"
                );
            }
        }
        assert_eq!(
            match_lines(&stmt, &led).2,
            [(1, 0), (4, 4), (0, 1), (2, 3), (3, 2), (6, 5), (7, 6)]
        );
        let mut nine = stmt.to_vec();
        nine.push(led[2].clone());
        assert_eq!(match_lines(&nine, &led), scan_matches(&nine, &led));
    }

    #[test]
    fn schedule_tieout_accepts_xero_tb_v1_contract_fixture() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../contracts/xero-trial-balance-v1/fixtures");
        let dir = TempDir::new();
        let sched = dir.join("sched.csv");
        // passing.csv: 090 Business Bank Account YTDDebit 15234.50, 800 Trade Creditors YTDCredit 15234.50.
        fs::write(
            &sched,
            "ScheduleType,AccountCode,OpeningBalance,Additions,Release,ClosingBalance\n\
             prepaid_expenses,090,14034.50,1200.00,0.00,15234.50\n\
             accruals,800,14034.50,1200.00,0.00,15234.50\n",
        )
        .unwrap();
        let out = schedule_tieout(&sched, &fixtures.join("passing.csv"), None).unwrap();
        assert!(out.at("status").is_str("PASS"), "{out:?}");
        assert_eq!(out.at("variances_count").as_plain_int(), Some(&0.into()));

        // Legacy 6-column health-check TB (carrying AccountName/Debit/Credit) remains supported.
        let legacy6 = dir.join("legacy6.csv");
        fs::write(
            &legacy6,
            "AccountCode,AccountName,OpeningBalance,Debit,Credit,ClosingBalance\n\
             090,Business Bank Account,14034.50,1200.00,0.00,15234.50\n\
             800,Trade Creditors,-14034.50,0.00,1200.00,-15234.50\n",
        )
        .unwrap();
        let legacy_out = schedule_tieout(&sched, &legacy6, None).unwrap();
        assert!(legacy_out.at("status").is_str("PASS"), "{legacy_out:?}");

        // Contract failing fixtures and hybrid headers are rejected.
        assert!(schedule_tieout(&sched, &fixtures.join("failing_movement.csv"), None).is_err());
        assert!(schedule_tieout(&sched, &fixtures.join("failing_ytd.csv"), None).is_err());
        let hybrid = dir.join("hybrid.csv");
        fs::write(
            &hybrid,
            "ReportDate,Tenant,Section,AccountID,AccountName,AccountCode,Debit,Credit,YTDDebit,YTDCredit,ClosingBalance\n\
             2026-06-30,Demo,Assets,id-1,Bank,090,0,0,10,0,10\n",
        )
        .unwrap();
        assert!(schedule_tieout(&sched, &hybrid, None).is_err());
    }
}
