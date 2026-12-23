// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Reproduction and acceptance tests for `monthly_movement` and `ytd_rollforward`.

#[path = "support/temp.rs"]
mod temp;

use monthly_close_control_plane::{
    engine::{self, CloseReviewPack, ReviewConfig},
    models::Status,
    report, viewer,
};
use std::{fs, path::Path};
use temp::TempDir;

const HEADER: &str =
    "ReportDate,Tenant,Section,AccountID,AccountName,AccountCode,Debit,Credit,YTDDebit,YTDCredit\n";

fn write_pair(temp: &TempDir, prior: &str, current: &str) -> ReviewConfig {
    let prior_path = temp.join("prior.csv");
    let current_path = temp.join("current.csv");
    fs::write(&prior_path, format!("{HEADER}{prior}")).unwrap();
    fs::write(&current_path, format!("{HEADER}{current}")).unwrap();
    ReviewConfig::new(current_path, prior_path)
}

fn write_and_verify_pack(pack: &CloseReviewPack, dir: &Path) -> viewer::VerifiedPack {
    let files = report::rendered(pack).unwrap();
    fs::create_dir(dir).unwrap();
    for (name, bytes) in report::PACK_FILE_NAMES.into_iter().zip(files) {
        fs::write(dir.join(name), bytes).unwrap();
    }
    viewer::verify_pack(dir).unwrap()
}

const MAY_EVEN: &str = "\
2026-05-31,Fabricated Lumbridge Pty Ltd,Assets,100,Operating Bank,1000,15000.00,0.00,665000.00,0.00
2026-05-31,Fabricated Lumbridge Pty Ltd,Revenue,300,Sales Revenue,4000,0.00,60000.00,0.00,660000.00
2026-05-31,Fabricated Lumbridge Pty Ltd,Expenses,500,Wages and Salaries,6000,40000.00,0.00,440000.00,0.00
2026-05-31,Fabricated Lumbridge Pty Ltd,Expenses,510,Rent,6100,5000.00,0.00,55000.00,0.00
2026-05-31,Fabricated Lumbridge Pty Ltd,Equity,900,Issued Capital,3000,0.00,0.00,0.00,500000.00
";

#[test]
fn june_partial_and_missing_postings_raise_review_naming_sales_wages_and_rent() {
    let temp = TempDir::new();
    let june_incomplete = "\
2026-06-30,Fabricated Lumbridge Pty Ltd,Assets,100,Operating Bank,1000,14600.00,0.00,679600.00,0.00
2026-06-30,Fabricated Lumbridge Pty Ltd,Revenue,300,Sales Revenue,4000,0.00,15000.00,0.00,675000.00
2026-06-30,Fabricated Lumbridge Pty Ltd,Expenses,500,Wages and Salaries,6000,400.00,0.00,440400.00,0.00
2026-06-30,Fabricated Lumbridge Pty Ltd,Expenses,510,Rent,6100,0.00,0.00,55000.00,0.00
2026-06-30,Fabricated Lumbridge Pty Ltd,Equity,900,Issued Capital,3000,0.00,0.00,0.00,500000.00
";
    let pack = engine::review_close(&write_pair(&temp, MAY_EVEN, june_incomplete)).unwrap();
    assert_eq!(pack.status, Status::Review);
    let movement: Vec<_> = pack
        .exceptions
        .iter()
        .filter(|item| item.control == "monthly_movement")
        .collect();
    assert_eq!(movement.len(), 3, "{:?}", pack.exceptions);
    let ids: Vec<_> = movement
        .iter()
        .map(|item| item.account_id.as_str())
        .collect();
    assert_eq!(ids, ["300", "500", "510"]);
    assert!(movement[0].reason.contains("-15000.00") && movement[0].reason.contains("-60000.00"));
    assert!(movement[1].reason.contains("400.00") && movement[1].reason.contains("40000.00"));
    assert!(
        movement[2]
            .reason
            .contains("No movement was posted this month")
    );
    let queries = pack.client_queries().unwrap();
    assert_eq!(queries.len(), 3);
    assert!(queries.iter().all(|q| q.control == "monthly_movement"));
    assert!(queries[2].question.contains("no net movement"));
    assert!(queries[0].question.contains("drove the change"));
    let verified = write_and_verify_pack(&pack, &temp.join("pack"));
    assert_eq!(verified.exceptions.len(), 3);
}

#[test]
fn backdated_posting_into_closed_month_raises_ytd_rollforward_exception() {
    let temp = TempDir::new();
    let june_backdated = "\
2026-06-30,Fabricated Lumbridge Pty Ltd,Assets,100,Operating Bank,1000,15000.00,0.00,677000.00,0.00
2026-06-30,Fabricated Lumbridge Pty Ltd,Revenue,300,Sales Revenue,4000,0.00,60000.00,0.00,720000.00
2026-06-30,Fabricated Lumbridge Pty Ltd,Expenses,500,Wages and Salaries,6000,40000.00,0.00,483000.00,0.00
2026-06-30,Fabricated Lumbridge Pty Ltd,Expenses,510,Rent,6100,5000.00,0.00,60000.00,0.00
2026-06-30,Fabricated Lumbridge Pty Ltd,Equity,900,Issued Capital,3000,0.00,0.00,0.00,500000.00
";
    let pack = engine::review_close(&write_pair(&temp, MAY_EVEN, june_backdated)).unwrap();
    assert_eq!(pack.status, Status::Review);
    let rollforward: Vec<_> = pack
        .exceptions
        .iter()
        .filter(|item| item.control == "ytd_rollforward")
        .collect();
    assert_eq!(rollforward.len(), 2, "{:?}", pack.exceptions);
    let ids: Vec<_> = rollforward
        .iter()
        .map(|item| item.account_id.as_str())
        .collect();
    assert_eq!(ids, ["100", "500"]);
    assert_eq!(
        rollforward[0].difference.as_ref().unwrap().to_sci_string(),
        "-3000.00"
    );
    assert_eq!(
        rollforward[1].difference.as_ref().unwrap().to_sci_string(),
        "3000.00"
    );
    let queries = pack.client_queries().unwrap();
    assert_eq!(queries.len(), 2);
    assert!(queries.iter().all(|q| q.control == "ytd_rollforward"));
    assert!(
        queries
            .iter()
            .all(|q| q.question.contains("posted, changed or deleted"))
    );
    let verified = write_and_verify_pack(&pack, &temp.join("pack"));
    assert_eq!(verified.exceptions.len(), 2);
}

#[test]
fn twelve_even_months_keep_movement_and_rollforward_clean_and_june_passes() {
    let dates = [
        "2025-07-31",
        "2025-08-31",
        "2025-09-30",
        "2025-10-31",
        "2025-11-30",
        "2025-12-31",
        "2026-01-31",
        "2026-02-28",
        "2026-03-31",
        "2026-04-30",
        "2026-05-31",
        "2026-06-30",
    ];
    let month_csv = |date: &str, month: u64| {
        let bank_ytd = 500_000 + month * 15_000;
        let sales_ytd = month * 60_000;
        let wages_ytd = month * 40_000;
        let rent_ytd = month * 5_000;
        format!(
            "{date},Fabricated Lumbridge Pty Ltd,Assets,100,Operating Bank,1000,15000.00,0.00,{bank_ytd}.00,0.00\n\
             {date},Fabricated Lumbridge Pty Ltd,Revenue,300,Sales Revenue,4000,0.00,60000.00,0.00,{sales_ytd}.00\n\
             {date},Fabricated Lumbridge Pty Ltd,Expenses,500,Wages and Salaries,6000,40000.00,0.00,{wages_ytd}.00,0.00\n\
             {date},Fabricated Lumbridge Pty Ltd,Expenses,510,Rent,6100,5000.00,0.00,{rent_ytd}.00,0.00\n\
             {date},Fabricated Lumbridge Pty Ltd,Equity,900,Issued Capital,3000,0.00,0.00,0.00,500000.00\n"
        )
    };
    let temp = TempDir::new();
    for window in dates.windows(2).enumerate() {
        let (index, pair) = window;
        let prior = month_csv(pair[0], (index + 1) as u64);
        let current = month_csv(pair[1], (index + 2) as u64);
        let pack = engine::review_close(&write_pair(&temp, &prior, &current)).unwrap();
        assert!(
            pack.exceptions
                .iter()
                .all(|e| e.control != "monthly_movement" && e.control != "ytd_rollforward"),
            "{} -> {}: {:?}",
            pair[0],
            pair[1],
            pack.exceptions
        );
        if pair[1] == "2026-06-30" {
            assert_eq!(pack.status, Status::Pass, "{:?}", pack.exceptions);
            assert!(pack.exceptions.is_empty());
        }
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "single edge-case matrix for monthly_movement branches"
)]
fn monthly_movement_covers_nil_prior_sign_change_offsetting_zero_and_skips() {
    let temp = TempDir::new();
    let prior = "\
2026-05-31,Sample Co,Assets,100,Bank,1000,100000.00,0.00,1000000.00,0.00
2026-05-31,Sample Co,revenue,300,Small Change Sales,4000,0.00,100000.00,0.00,1000000.00
2026-05-31,Sample Co,Expenses,500,Nil Prior Expense,6000,0.00,0.00,0.00,0.00
2026-05-31,Sample Co,Expenses,510,Sign Flip Expense,6100,3000.00,0.00,30000.00,0.00
2026-05-31,Sample Co,Expenses,520,Offsetting Expense,6200,5000.00,0.00,50000.00,0.00
2026-05-31,Sample Co,Expenses,530,Seasonal Zero,6300,0.00,0.00,10000.00,0.00
2026-05-31,Sample Co,Expenses,540,Subthreshold Nil,6400,500.00,0.00,10000.00,0.00
2026-05-31,Sample Co,Equity,900,Capital,3000,0.00,8500.00,0.00,100000.00
";
    let current = "\
2026-06-30,Sample Co,Assets,100,Bank,1000,104500.00,0.00,1104500.00,0.00
2026-06-30,Sample Co,revenue,300,Small Change Sales,4000,0.00,105000.00,0.00,1105000.00
2026-06-30,Sample Co,Expenses,500,Nil Prior Expense,6000,2500.00,0.00,2500.00,0.00
2026-06-30,Sample Co,Expenses,510,Sign Flip Expense,6100,0.00,2000.00,28000.00,0.00
2026-06-30,Sample Co,Expenses,520,Offsetting Expense,6200,5000.00,5000.00,50000.00,0.00
2026-06-30,Sample Co,Expenses,530,Seasonal Zero,6300,0.00,0.00,10000.00,0.00
2026-06-30,Sample Co,Expenses,540,Subthreshold Nil,6400,0.00,0.00,10000.00,0.00
2026-06-30,Sample Co,Expenses,550,New Account,6500,0.00,0.00,0.00,0.00
2026-06-30,Sample Co,Equity,900,Capital,3000,0.00,0.00,0.00,100000.00
";
    let config = write_pair(&temp, prior, current);
    let pack = engine::review_close(&config).unwrap();
    let movement: Vec<_> = pack
        .exceptions
        .iter()
        .filter(|e| e.control == "monthly_movement")
        .collect();
    let ids: Vec<_> = movement.iter().map(|e| e.account_id.as_str()).collect();
    assert_eq!(ids, ["500", "510", "520"], "{:?}", pack.exceptions);
    assert!(movement[0].percentage_change.is_none());
    assert!(
        movement[0]
            .reason
            .contains("against a nil figure (0.00) in the prior file")
    );
    assert!(movement[1].reason.contains("changed sign"));
    assert!(!movement[2].reason.contains("No movement was posted"));

    let verified = write_and_verify_pack(&pack, &temp.join("pack"));
    let row_500 = verified
        .exceptions
        .iter()
        .find(|row| {
            row.at("control").is_str("monthly_movement") && row.at("account_id").is_str("500")
        })
        .unwrap();
    assert!(
        row_500
            .at("percentage_change")
            .is_str("n/a (prior period zero)")
    );
    let queries = pack.client_queries().unwrap();
    let q520 = queries
        .iter()
        .find(|q| q.control == "monthly_movement" && q.account_id == "520")
        .unwrap();
    assert!(q520.question.contains("no net movement"));
}

#[test]
fn monthly_movement_skips_only_the_3_balance_sheet_sections() {
    let temp = TempDir::new();
    let prior = "\
2026-05-31,Sample Co,Assets,100,Bank,1000,5000.00,0.00,5000.00,0.00
2026-05-31,Sample Co,LIABILITIES,200,Loan,2000,0.00,5000.00,0.00,5000.00
2026-05-31,Sample Co,Equity,300,Capital,3000,0.00,5000.00,0.00,5000.00
2026-05-31,Sample Co,Income,400,Sales,4000,0.00,5000.00,0.00,5000.00
2026-05-31,Sample Co,Direct Costs,500,Materials,5000,5000.00,0.00,5000.00,0.00
2026-05-31,Sample Co,Operating Expenses,600,Wages,6000,5000.00,0.00,5000.00,0.00
";
    let current = prior
        .replace("2026-05-31", "2026-06-30")
        .replace(",5000.00,0.00,5000.00,0.00", ",0.00,0.00,5000.00,0.00")
        .replace(",0.00,5000.00,0.00,5000.00", ",0.00,0.00,0.00,5000.00");
    let pack = engine::review_close(&write_pair(&temp, prior, &current)).unwrap();
    let flagged: Vec<_> = pack
        .exceptions
        .iter()
        .map(|item| (item.control.as_str(), item.account_id.as_str()))
        .collect();
    assert_eq!(
        flagged,
        [
            ("monthly_movement", "400"),
            ("monthly_movement", "500"),
            ("monthly_movement", "600"),
        ]
    );
    assert!(pack.exceptions[0].reason.contains("in the prior file"));
}

#[test]
fn monthly_movement_query_across_fy_reset_omits_year_reset_caveat() {
    let temp = TempDir::new();
    let prior = "\
2026-06-30,Sample Co,Assets,100,Bank,1000,10000.00,0.00,120000.00,0.00
2026-06-30,Sample Co,Revenue,300,Sales,4000,0.00,10000.00,0.00,120000.00
";
    let current = "\
2026-07-31,Sample Co,Assets,100,Bank,1000,2000.00,0.00,122000.00,0.00
2026-07-31,Sample Co,Revenue,300,Sales,4000,0.00,2000.00,0.00,2000.00
2026-07-31,Sample Co,Equity,900,Retained Earnings,3000,0.00,0.00,0.00,120000.00
";
    let pack = engine::review_close(&write_pair(&temp, prior, current)).unwrap();
    let queries = pack.client_queries().unwrap();
    let movement_q = queries
        .iter()
        .find(|q| q.control == "monthly_movement" && q.account_id == "300")
        .unwrap();
    assert!(!movement_q.evidence_requested.contains("30 June"));
    let variance_q = queries
        .iter()
        .find(|q| q.control == "period_variance" && q.account_id == "300")
        .unwrap();
    assert!(variance_q.evidence_requested.contains("30 June"));
}

#[test]
fn ytd_rollforward_not_run_covers_all_four_reasons_with_no_client_query() {
    let cases = [
        (
            "2026-06-30",
            "2026-07-31",
            "different Australian financial years",
        ),
        ("2026-08-15", "2026-08-31", "same calendar month"),
        ("2026-07-31", "2026-09-30", "2 months apart"),
        ("2026-07-30", "2026-08-31", "is not a month end"),
    ];
    for (index, (prior_date, current_date, expected_phrase)) in cases.into_iter().enumerate() {
        let temp = TempDir::new();
        let row = |date: &str| {
            format!(
                "{date},Sample Co,Assets,100,Bank,1000,100.00,0.00,1000.00,0.00\n\
                 {date},Sample Co,Equity,900,Capital,3000,0.00,100.00,0.00,1000.00\n"
            )
        };
        let pack =
            engine::review_close(&write_pair(&temp, &row(prior_date), &row(current_date))).unwrap();
        assert_eq!(pack.status, Status::Review);
        assert!(
            pack.controls_not_run
                .iter()
                .any(|name| name == "ytd_rollforward"),
            "case {index}"
        );
        let rf: Vec<_> = pack
            .exceptions
            .iter()
            .filter(|e| e.control == "ytd_rollforward")
            .collect();
        assert_eq!(rf.len(), 1, "case {index}");
        assert!(rf[0].account_id.is_empty());
        assert!(
            rf[0].reason.contains(expected_phrase),
            "case {index}: {}",
            rf[0].reason
        );
        assert!(
            pack.client_queries()
                .unwrap()
                .iter()
                .all(|q| q.control != "ytd_rollforward")
        );
        write_and_verify_pack(&pack, &temp.join("pack"));
    }
}

#[test]
fn ytd_rollforward_flags_absent_prior_account_and_new_account_with_prior_ytd() {
    let temp = TempDir::new();
    let prior = "\
2026-07-31,Sample Co,Assets,100,Bank,1000,0.00,0.00,10000.00,0.00
2026-07-31,Sample Co,Liabilities,200,Old Liability,2000,0.00,0.00,0.00,1000.00
2026-07-31,Sample Co,Equity,900,Capital,3000,0.00,0.00,0.00,9000.00
";
    let current = "\
2026-08-31,Sample Co,Assets,100,Bank,1000,500.00,0.00,10500.00,0.00
2026-08-31,Sample Co,Liabilities,210,New Liability,2100,0.00,500.00,0.00,1500.00
2026-08-31,Sample Co,Equity,900,Capital,3000,0.00,0.00,0.00,9000.00
";
    let pack = engine::review_close(&write_pair(&temp, prior, current)).unwrap();
    let rf: Vec<_> = pack
        .exceptions
        .iter()
        .filter(|e| e.control == "ytd_rollforward")
        .collect();
    assert_eq!(rf.len(), 2, "{:?}", pack.exceptions);
    assert_eq!(rf[0].account_id, "200");
    assert!(
        rf[0]
            .reason
            .contains("absent from the current trial balance")
    );
    assert_eq!(rf[1].account_id, "210");
    assert!(rf[1].reason.contains("backdated into a closed month"));
    let rf_queries: Vec<_> = pack
        .client_queries()
        .unwrap()
        .into_iter()
        .filter(|q| q.control == "ytd_rollforward")
        .collect();
    assert_eq!(rf_queries.len(), 2);
}
