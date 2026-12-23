// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Frozen multi-line normal-activity benchmark.
//!
//! Runs the stock close-control engine and ASA 240 / Benford journal-entry
//! tests against a pre-registered 32-account, 64-journal (172-line)
//! fabricated Australian SME month-end close without tuning any threshold.
//! Every alert raised on the clean normal-activity close counts as a false
//! alarm and is printed verbatim by `-- --nocapture`; the README's
//! `## Multi-line normal-activity benchmark` tables must match the measured
//! counts.

#[path = "support/temp.rs"]
mod temp;

use monthly_close_control_plane::{
    decimal::Decimal,
    engine::{self, CloseReviewPack, ReviewConfig},
    journal_entries,
    loader::{self, SourceSnapshot},
    models::{Control, Status},
    pyjson::Json,
};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
use temp::TempDir;

const README: &str = include_str!("../README.md");
const PERIOD_END: &str = "2026-06-30";

const FROZEN_MANIFEST: [(&str, &str); 10] = [
    (
        "balance_policy.csv",
        "0281587aaa88e17d5eddc2512d3ca7b84c2ae98d8648d0243c03b7404e0e9139",
    ),
    (
        "contacts.csv",
        "ab53dd242e72d25394f5709f7dce7e4bd2f4c2c113889203f8ffbc3539d5363c",
    ),
    (
        "current_tb.csv",
        "93c2c31453fce41c9e1c1f68e53fcd3b017488f7744fcc7045a785e4d82c8234",
    ),
    (
        "gst_mapping.csv",
        "214be9d619fc372b9dfb13d9c25e09f94b9d736da6ef3c1ae71bfd503f75f5d4",
    ),
    (
        "gst_settlements.csv",
        "5d87e2223cc63ee70fcb781cf17ae105e6460780748c4647de0b5c274a6a9b2c",
    ),
    (
        "journals.csv",
        "08744087125316ffa38ce0839eaef0caa2f6dd5767e752e506d25976e950cfe5",
    ),
    (
        "mapping.csv",
        "c4a0f1af41b199d90858e0ecbe0b22f0c1b052828b21f603b3204b23c226993d",
    ),
    (
        "mapping_policy.csv",
        "b6a19ac737e77f2b56b3846a3fc9308873f410069fab5112a4505c7f45d83dcc",
    ),
    (
        "prior_tb.csv",
        "b37f73326bd348253ab12c894199384a15961977ae3bc687195110527c44e5e2",
    ),
    (
        "subledger.csv",
        "e048c1473d5f0c8a11b37944eec8792c4bf7c7a219262fa91e9790d2c670b458",
    ),
];

const CLOSE_CONTROLS: [Control; 14] = [
    Control::TrialBalanceIntegrity,
    Control::FinancialYearReset,
    Control::PeriodComparison,
    Control::PeriodVariance,
    Control::MonthlyMovement,
    Control::YtdRollforward,
    Control::AccountMetadata,
    Control::AccountMapping,
    Control::MappingCompatibility,
    Control::BalancePolicy,
    Control::SubledgerReconciliation,
    Control::GstReasonableness,
    Control::ReconciliationCoverage,
    Control::ContactRegister,
];

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("benchmark-multiline")
}

fn fixture(name: &str) -> PathBuf {
    fixture_dir().join(name)
}

/// Stock close configuration: never overrides any threshold or tolerance.
fn stock_config(dir: &Path) -> ReviewConfig {
    let mut config = ReviewConfig::new(dir.join("current_tb.csv"), dir.join("prior_tb.csv"));
    config.mapping_path = Some(dir.join("mapping.csv"));
    config.mapping_policy_path = Some(dir.join("mapping_policy.csv"));
    config.balance_policy_path = Some(dir.join("balance_policy.csv"));
    config.subledger_path = Some(dir.join("subledger.csv"));
    config.gst_mapping_path = Some(dir.join("gst_mapping.csv"));
    config.gst_settlements_path = Some(dir.join("gst_settlements.csv"));
    config.contacts_path = Some(dir.join("contacts.csv"));
    config.required_controls = vec![Control::ReconciliationCoverage.as_str().to_owned()];
    config
}

fn control_counts(pack: &CloseReviewPack) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for item in &pack.exceptions {
        *counts.entry(item.control.clone()).or_insert(0) += 1;
    }
    counts
}

fn journal_counts(report: &Json) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for item in report.at("findings").as_array().unwrap() {
        let test = item.at("test").as_pystr().unwrap().to_utf8().unwrap();
        *counts.entry(test).or_insert(0) += 1;
    }
    counts
}

fn close_table(counts: &BTreeMap<String, usize>, total: usize) -> Vec<String> {
    let mut rows = vec![
        "| Close control (stock thresholds) | Normal-activity false alarms |".to_owned(),
        "| --- | ---: |".to_owned(),
    ];
    for control in CLOSE_CONTROLS {
        let id = control.as_str();
        rows.push(format!(
            "| `{id}` | {} |",
            counts.get(id).copied().unwrap_or(0)
        ));
    }
    rows.push(format!("| Total | {total} |"));
    rows
}

fn journal_table(report: &Json, counts: &BTreeMap<String, usize>) -> Vec<String> {
    let mut rows = vec![
        "| Journal-entry check (64 journals, 172 lines) | Normal-activity flags |".to_owned(),
        "| --- | ---: |".to_owned(),
    ];
    for test in journal_entries::TESTS {
        rows.push(format!(
            "| `{test}` | {} |",
            counts.get(test).copied().unwrap_or(0)
        ));
    }
    let total = report.at("findings").as_array().unwrap().len();
    let benford = report.at("benford");
    let mad = benford
        .at("mean_absolute_deviation")
        .as_pystr()
        .unwrap()
        .to_utf8()
        .unwrap();
    let band = benford
        .at("conformity")
        .as_pystr()
        .unwrap()
        .to_utf8()
        .unwrap();
    rows.push(format!("| Total ASA 240 flags | {total} |"));
    rows.push(format!("| `benford` first-digit MAD | {mad} ({band}) |"));
    rows
}

fn documented_tables() -> Vec<&'static str> {
    let section: Vec<&str> = README
        .lines()
        .skip_while(|line| *line != "## Multi-line normal-activity benchmark")
        .skip(1)
        .take_while(|line| !line.starts_with("## "))
        .collect();
    assert!(
        !section.is_empty(),
        "README.md has no '## Multi-line normal-activity benchmark' section"
    );
    section
        .into_iter()
        .filter(|line| line.starts_with('|'))
        .collect()
}

fn copy_frozen_fixtures(dest: &Path) {
    for (name, _) in FROZEN_MANIFEST {
        fs::copy(fixture(name), dest.join(name)).unwrap();
    }
}

#[test]
fn frozen_fixture_manifest_matches_sha256() {
    for (name, expected) in FROZEN_MANIFEST {
        let snapshot = SourceSnapshot::capture(&fixture(name), name).unwrap();
        assert_eq!(
            snapshot.sha256, expected,
            "frozen fixture {name} changed; re-register the benchmark intentionally"
        );
    }
}

fn journal_account_totals(path: &Path) -> (BTreeMap<String, Decimal>, BTreeMap<String, Decimal>) {
    let mut debits: BTreeMap<String, Decimal> = BTreeMap::new();
    let mut credits: BTreeMap<String, Decimal> = BTreeMap::new();
    for line in fs::read_to_string(path).unwrap().lines().skip(1) {
        let cols: Vec<&str> = line.split(',').collect();
        let acc = cols[1].to_owned();
        let dr = Decimal::parse(cols[7]).unwrap();
        let cr = Decimal::parse(cols[8]).unwrap();
        let d = debits.entry(acc.clone()).or_insert_with(Decimal::zero);
        *d = d.add(&dr).value;
        let c = credits.entry(acc).or_insert_with(Decimal::zero);
        *c = c.add(&cr).value;
    }
    (debits, credits)
}

#[test]
fn current_trial_balance_ties_to_prior_plus_journals() {
    let prior_snap = SourceSnapshot::capture(&fixture("prior_tb.csv"), "prior").unwrap();
    let curr_snap = SourceSnapshot::capture(&fixture("current_tb.csv"), "current").unwrap();
    let prior_rows = loader::load_canonical_tb(&prior_snap).unwrap();
    let curr_rows = loader::load_canonical_tb(&curr_snap).unwrap();
    assert_eq!(curr_rows.len(), 32);
    let (j_debits, j_credits) = journal_account_totals(&fixture("journals.csv"));
    let prior_map: BTreeMap<_, _> = prior_rows
        .iter()
        .map(|row| (row.account_id.as_str(), row))
        .collect();
    for (index, row) in curr_rows.iter().enumerate() {
        let prior = prior_map[row.account_id.as_str()];
        let dr = j_debits
            .get(&row.account_id)
            .cloned()
            .unwrap_or_else(Decimal::zero);
        let cr = j_credits
            .get(&row.account_id)
            .cloned()
            .unwrap_or_else(Decimal::zero);
        assert_eq!(row.debit, dr, "period debit mismatch at row {index}");
        assert_eq!(row.credit, cr, "period credit mismatch at row {index}");
        let expected_ytd = prior.ytd_net().add(&dr).value.sub(&cr).value;
        assert_eq!(
            row.ytd_net(),
            expected_ytd,
            "YTD net mismatch at row {index}"
        );
    }
}

/// `cargo test --test benchmark_multiline -- --nocapture` prints the exact
/// false-alarm counts at stock thresholds and fails if the README drifts.
#[test]
fn frozen_multiline_normal_activity_false_alarms_match_readme() {
    let dir = fixture_dir();
    let pack = engine::review_close(&stock_config(&dir)).unwrap();
    let close = control_counts(&pack);
    let jreport =
        journal_entries::journal_entry_tests(&fixture("journals.csv"), "AUD", PERIOD_END).unwrap();
    let jcounts = journal_counts(&jreport);

    let mut expected = close_table(&close, pack.exceptions.len());
    expected.extend(journal_table(&jreport, &jcounts));
    println!("{}", expected.join("\n"));

    assert_eq!(pack.status, Status::Review);
    assert_eq!(pack.exceptions.len(), 10);
    assert_eq!(close.get("period_variance"), Some(&6));
    assert_eq!(close.get("monthly_movement"), Some(&3));
    assert_eq!(close.get("ytd_rollforward"), None);
    assert_eq!(close.get("gst_reasonableness"), Some(&1));
    assert_eq!(jreport.at("journal_count").as_plain_int(), Some(&64.into()));
    assert_eq!(jreport.at("line_count").as_plain_int(), Some(&172.into()));
    assert_eq!(jreport.at("findings").as_array().unwrap().len(), 16);
    assert_eq!(
        documented_tables(),
        expected,
        "README Multi-line normal-activity benchmark tables differ from tests/benchmark_multiline.rs"
    );
}

#[test]
fn planted_anomalies_raise_above_the_normal_activity_baseline() {
    let temp = TempDir::new();
    copy_frozen_fixtures(&temp.0);
    // Plant 1: $325.00 Trade Creditors (200) subledger gap.
    let sub_path = temp.join("subledger.csv");
    let sub = fs::read_to_string(&sub_path).unwrap();
    let updated_sub = sub.replacen(
        "Fabricated Falador,200,-31570.55",
        "Fabricated Falador,200,-31245.55",
        1,
    );
    assert_ne!(sub, updated_sub);
    fs::write(&sub_path, updated_sub).unwrap();
    // Plant 2: $180.00 GST Collected settlement misstatement.
    let gst_path = temp.join("gst_settlements.csv");
    let gst = fs::read_to_string(&gst_path).unwrap();
    let updated_gst = gst.replacen(
        "BAS-2026-05-collected,9420.00,collected",
        "BAS-2026-05-collected,9240.00,collected",
        1,
    );
    assert_ne!(gst, updated_gst);
    fs::write(&gst_path, updated_gst).unwrap();

    let pack = engine::review_close(&stock_config(&temp.0)).unwrap();
    let counts = control_counts(&pack);
    assert_eq!(pack.exceptions.len(), 12);
    assert_eq!(counts.get("subledger_reconciliation"), Some(&1));
    assert_eq!(counts.get("gst_reasonableness"), Some(&2));
    assert_eq!(counts.get("period_variance"), Some(&6));
    assert_eq!(counts.get("monthly_movement"), Some(&3));
    assert_eq!(counts.get("ytd_rollforward"), None);

    // Plant 3: an unbalanced journal in the general-ledger listing.
    let j_path = temp.join("journals.csv");
    let mut journals = fs::read_to_string(&j_path).unwrap();
    journals.push_str(
        "Fabricated Falador,640,AUD,J-065,2026-06-25,ERR-01,Planted unbalanced test,250.00,0.00\n\
         Fabricated Falador,100,AUD,J-065,2026-06-25,ERR-01,Planted unbalanced test,0.00,240.00\n",
    );
    fs::write(&j_path, journals).unwrap();
    let jreport = journal_entries::journal_entry_tests(&j_path, "AUD", PERIOD_END).unwrap();
    let jcounts = journal_counts(&jreport);
    assert_eq!(jcounts.get("unbalanced_journal"), Some(&1));
}
