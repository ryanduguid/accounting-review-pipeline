// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Integration tests for deterministic review sampling (CLI, engine, report and viewer).

#[path = "support/temp.rs"]
mod temp;

use monthly_close_control_plane::{
    engine::{self, ReviewConfig},
    pyjson::{self, Json},
    report,
    sampling::{ALGORITHM, SampleRequest},
    viewer,
};
use std::{collections::BTreeMap, fs, path::Path, process::Command};
use temp::TempDir;

const PRIOR_TB: &str = "\
ReportDate,Tenant,Section,AccountID,AccountName,AccountCode,Debit,Credit,YTDDebit,YTDCredit
2026-07-31,Sample Co,Assets,100,Operating Bank,1000,5000.00,0.00,105000.00,0.00
2026-07-31,Sample Co,Assets,110,Trade Debtors,1100,3000.00,0.00,73000.00,0.00
2026-07-31,Sample Co,Liabilities,200,Trade Creditors,2000,0.00,4000.00,0.00,58000.00
2026-07-31,Sample Co,Revenue,300,Sales Revenue,4000,0.00,4000.00,0.00,120000.00
";

const CURRENT_TB: &str = "\
ReportDate,Tenant,Section,AccountID,AccountName,AccountCode,Debit,Credit,YTDDebit,YTDCredit
2026-08-31,Sample Co,Assets,100,Operating Bank,1000,400.00,0.00,105400.00,0.00
2026-08-31,Sample Co,Assets,110,Trade Debtors,1100,200.00,0.00,73200.00,0.00
2026-08-31,Sample Co,Liabilities,200,Trade Creditors,2000,0.00,300.00,0.00,58300.00
2026-08-31,Sample Co,Revenue,300,Sales Revenue,4000,0.00,300.00,0.00,120300.00
";

fn write_tbs(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let current = dir.join("current.csv");
    let prior = dir.join("prior.csv");
    fs::write(&current, CURRENT_TB).unwrap();
    fs::write(&prior, PRIOR_TB).unwrap();
    (current, prior)
}

fn run_cli(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_close-control"))
        .args(args)
        .output()
        .unwrap()
}

fn obj_mut<'a>(value: &'a mut Json, key: &str) -> &'a mut Json {
    match value {
        Json::Object(entries) => entries
            .iter_mut()
            .find(|(k, _)| k.is(key))
            .map(|(_, v)| v)
            .unwrap(),
        _ => panic!("expected JSON object"),
    }
}

fn payloads_for_sample(requested: usize, seed: &str) -> BTreeMap<String, Vec<u8>> {
    let dir = TempDir::new();
    let (current, prior) = write_tbs(&dir.0);
    let config = ReviewConfig::new(current, prior);
    let sample = SampleRequest::new(requested, seed.into()).unwrap();
    let pack = engine::review_close_with_sample(&config, &sample).unwrap();
    report::PACK_FILE_NAMES
        .into_iter()
        .zip(report::rendered(&pack).unwrap())
        .map(|(name, bytes)| (name.to_owned(), bytes))
        .collect()
}

fn mutate_pack_json(
    payloads: &BTreeMap<String, Vec<u8>>,
    edit: impl FnOnce(&mut Json),
) -> BTreeMap<String, Vec<u8>> {
    let mut mutated = payloads.clone();
    let mut doc =
        pyjson::loads(std::str::from_utf8(&mutated["close-review-pack.json"]).unwrap()).unwrap();
    edit(&mut doc);
    mutated.insert(
        "close-review-pack.json".into(),
        format!("{}\n", pyjson::pretty_utf8(&doc).unwrap()).into_bytes(),
    );
    mutated
}

fn mutate_pack_sample_consistent(
    payloads: &BTreeMap<String, Vec<u8>>,
    edit: impl FnOnce(&mut Json),
) -> BTreeMap<String, Vec<u8>> {
    let mut mutated = mutate_pack_json(payloads, edit);
    let doc =
        pyjson::loads(std::str::from_utf8(&mutated["close-review-pack.json"]).unwrap()).unwrap();
    let sample_lines = report::review_sample_lines(doc.at("review_sample"));
    let summary = std::str::from_utf8(&mutated["close-summary.md"]).unwrap();
    let nl = if summary.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let start = summary.find("## Review sample").unwrap();
    let end = summary.find("## Human acknowledgement").unwrap();
    let rebuilt = format!(
        "{}## Review sample{nl}{nl}{}{nl}{nl}{}",
        &summary[..start],
        sample_lines.join(nl),
        &summary[end..]
    );
    mutated.insert("close-summary.md".into(), rebuilt.into_bytes());
    mutated
}

#[test]
fn cli_review_sample_roundtrip_and_view_verification() {
    let dir = TempDir::new();
    let (current, prior) = write_tbs(&dir.0);
    let out = dir.join("pack");
    let review = run_cli(&[
        "review",
        "--current",
        current.to_str().unwrap(),
        "--prior",
        prior.to_str().unwrap(),
        "--output",
        out.to_str().unwrap(),
        "--sample",
        "2",
        "--seed",
        "wave18",
    ]);
    assert!(
        review.status.success(),
        "{}",
        String::from_utf8_lossy(&review.stderr)
    );
    let view = run_cli(&["view", "--pack-dir", out.to_str().unwrap()]);
    assert!(
        view.status.success(),
        "{}",
        String::from_utf8_lossy(&view.stderr)
    );
    let stdout = String::from_utf8_lossy(&view.stdout);
    assert!(stdout.contains("Review sample"));
    assert!(stdout.contains(ALGORITHM));
    assert!(stdout.contains("Selected: 2 of 4 current trial-balance account(s) (requested 2)."));
}

#[test]
fn review_without_sample_omits_json_member_and_markdown_section() {
    let dir = TempDir::new();
    let (current, prior) = write_tbs(&dir.0);
    let config = ReviewConfig::new(current, prior);
    let pack = engine::review_close(&config).unwrap();
    assert!(pack.review_sample.is_none());
    let json = report::as_json(&pack).unwrap();
    assert!(json.get("review_sample").is_none());
    let md = report::as_markdown(&pack).unwrap().to_utf8().unwrap();
    assert!(!md.contains("## Review sample"));
}

#[test]
fn sampling_never_filters_or_suppresses_exceptions() {
    let dir = TempDir::new();
    let (current, prior) = write_tbs(&dir.0);
    let subledger = dir.join("subledger.csv");
    fs::write(
        &subledger,
        "Tenant,AccountID,SubledgerBalance\nSample Co,110,99999.00\n",
    )
    .unwrap();
    let mut config = ReviewConfig::new(current, prior);
    config.subledger_path = Some(subledger);
    let baseline = engine::review_close(&config).unwrap();
    let sampled =
        engine::review_close_with_sample(&config, &SampleRequest::new(1, "wave19".into()).unwrap())
            .unwrap();
    assert_eq!(baseline.status, sampled.status);
    assert!(pyjson::py_eq(
        report::as_json(&baseline).unwrap().at("exceptions"),
        report::as_json(&sampled).unwrap().at("exceptions"),
        true,
    ));
    assert_eq!(baseline.exceptions.len(), 1);
    let sample = sampled.review_sample.unwrap();
    assert_eq!(sample.population, 4);
    assert_eq!(sample.selected, 1);
    assert!(
        sample
            .selected_accounts
            .iter()
            .all(|account| account.account_id != "110")
    );
    let invalid = SampleRequest {
        requested: 0,
        seed: "wave18".into(),
    };
    assert!(engine::review_close_with_sample(&config, &invalid).is_err());
}

#[test]
fn cli_rejects_invalid_sample_flags_and_workbench_sampling() {
    let dir = TempDir::new();
    let (current, prior) = write_tbs(&dir.0);
    let out = dir.join("pack");
    let c = current.to_str().unwrap();
    let p = prior.to_str().unwrap();
    let o = out.to_str().unwrap();
    let cases: &[(&str, &[&str])] = &[
        ("review", &["--sample", "2"]),
        ("review", &["--seed", "s"]),
        ("review", &["--sample", "0", "--seed", "s"]),
        (
            "review",
            &["--sample", "9223372036854775808", "--seed", "s"],
        ),
        ("review", &["--sample", "-1", "--seed", "s"]),
        ("review", &["--sample", "1.5", "--seed", "s"]),
        ("review", &["--sample", "2", "--seed", ""]),
        ("review", &["--sample", "2", "--seed", "   "]),
        ("review", &["--sample", "2", "--seed", "a\nb"]),
        ("review", &["--sample", "1", "--sample", "2", "--seed", "s"]),
        ("review", &["--sample", "1", "--seed", "a", "--seed", "b"]),
        ("workbench", &["--sample", "1", "--seed", "s"]),
    ];
    for (subcmd, extra) in cases {
        let mut args = vec![*subcmd, "--current", c, "--prior", p, "--output", o];
        args.extend_from_slice(extra);
        let output = run_cli(&args);
        assert!(
            !output.status.success(),
            "expected failure for args {args:?}"
        );
    }
}

#[test]
fn viewer_rejects_tampered_review_sample_metadata() {
    let valid = payloads_for_sample(2, "wave18");
    viewer::verify_payloads(&valid).unwrap();

    let bad_cases: &[(&str, Json)] = &[
        ("extra", Json::int(1)),
        ("algorithm", Json::str("other/v1")),
        ("seed", Json::int(1)),
        ("seed", Json::str("   ")),
        ("requested", Json::int(0)),
        ("requested", Json::int(-1)),
        ("population", Json::int(-1)),
        ("selected", Json::int(3)),
        ("selected_accounts", Json::Null),
    ];
    for (key, value) in bad_cases {
        let mutated = mutate_pack_json(&valid, |doc| {
            obj_mut(doc, "review_sample").set(key, value.clone());
        });
        assert!(
            viewer::verify_payloads(&mutated).is_err(),
            "expected rejection for review_sample.{key}"
        );
    }
    let truncated = mutate_pack_json(&valid, |doc| {
        if let Json::Array(arr) = obj_mut(obj_mut(doc, "review_sample"), "selected_accounts") {
            arr.pop();
        }
    });
    assert!(viewer::verify_payloads(&truncated).is_err());

    let clamped = payloads_for_sample(10, "wave18");
    let oversized_requested = mutate_pack_sample_consistent(&clamped, |doc| {
        obj_mut(doc, "review_sample").set(
            "requested",
            Json::Int(num_bigint::BigInt::from(i64::MAX) + 1),
        );
    });
    let err = viewer::verify_payloads(&oversized_requested).unwrap_err();
    assert!(
        err.contains("sample size") || err.contains("requested"),
        "unexpected error: {err}"
    );
}

#[test]
fn viewer_rejects_tampered_selected_accounts_and_markdown_drift() {
    let valid = payloads_for_sample(2, "wave18");
    let schema_cases: &[(&str, Json)] = &[
        ("extra", Json::str("x")),
        ("account_code", Json::int(1)),
        ("account_name", Json::str("bad\nname")),
    ];
    for (key, value) in schema_cases {
        let mutated = mutate_pack_json(&valid, |doc| {
            if let Json::Array(arr) = obj_mut(obj_mut(doc, "review_sample"), "selected_accounts") {
                arr[0].set(key, value.clone());
            }
        });
        assert!(viewer::verify_payloads(&mutated).is_err());
    }
    let swapped = mutate_pack_json(&valid, |doc| {
        if let Json::Array(arr) = obj_mut(obj_mut(doc, "review_sample"), "selected_accounts") {
            arr.swap(0, 1);
        }
    });
    assert!(viewer::verify_payloads(&swapped).is_err());
    let duplicated = mutate_pack_json(&valid, |doc| {
        if let Json::Array(arr) = obj_mut(obj_mut(doc, "review_sample"), "selected_accounts") {
            arr[1] = arr[0].clone();
        }
    });
    assert!(viewer::verify_payloads(&duplicated).is_err());
    let mut md_drift = valid.clone();
    let summary = String::from_utf8(md_drift["close-summary.md"].clone())
        .unwrap()
        .replace("requested 2", "requested 9");
    md_drift.insert("close-summary.md".into(), summary.into_bytes());
    assert!(viewer::verify_payloads(&md_drift).is_err());

    let mut missing_heading = valid.clone();
    let summary = String::from_utf8(missing_heading["close-summary.md"].clone())
        .unwrap()
        .replace("## Review sample", "Review sample");
    missing_heading.insert("close-summary.md".into(), summary.into_bytes());
    assert!(viewer::verify_payloads(&missing_heading).is_err());
}

#[test]
fn viewer_rejects_noncanonical_fields_and_mixed_tenants() {
    let valid = payloads_for_sample(2, "wave18");
    let canonical_cases: &[(&str, Json)] = &[
        ("account_name", Json::str("")),
        ("section", Json::str("")),
        ("account_id", Json::str(" ")),
        ("account_id", Json::str(" 100")),
        ("tenant", Json::str("Sample Co ")),
    ];
    for (key, value) in canonical_cases {
        let mutated = mutate_pack_sample_consistent(&valid, |doc| {
            if let Json::Array(arr) = obj_mut(obj_mut(doc, "review_sample"), "selected_accounts") {
                arr[0].set(key, value.clone());
            }
        });
        let err = viewer::verify_payloads(&mutated).unwrap_err();
        assert!(
            err.contains("without leading or trailing whitespace"),
            "unexpected error for {key}: {err}"
        );
    }
    let mixed_tenants = mutate_pack_sample_consistent(&valid, |doc| {
        if let Json::Array(arr) = obj_mut(obj_mut(doc, "review_sample"), "selected_accounts") {
            arr[1].set("tenant", Json::str("Other Co"));
        }
    });
    let err = viewer::verify_payloads(&mixed_tenants).unwrap_err();
    assert!(err.contains("single tenant"), "unexpected error: {err}");
}

#[test]
fn empty_population_sample_renders_consistently() {
    let sample = Json::object([
        ("algorithm", Json::str(ALGORITHM)),
        ("population", Json::int(0)),
        ("requested", Json::int(5)),
        ("seed", Json::str("wave18")),
        ("selected", Json::int(0)),
        ("selected_accounts", Json::Array(vec![])),
    ]);
    let lines = report::review_sample_lines(&sample);
    assert!(
        lines
            .iter()
            .any(|line| line == "No accounts were selected.")
    );
}

#[test]
fn review_help_advertises_sampling_and_workbench_help_omits_it() {
    let review_help = run_cli(&["review", "--help"]);
    assert!(review_help.status.success());
    let review_text = String::from_utf8(review_help.stdout).unwrap();
    assert!(review_text.contains("--sample") && review_text.contains("--seed"));

    let workbench_help = run_cli(&["workbench", "--help"]);
    assert!(workbench_help.status.success());
    let workbench_text = String::from_utf8(workbench_help.stdout).unwrap();
    assert!(!workbench_text.contains("--sample") && !workbench_text.contains("--seed"));

    let workbench_usage = run_cli(&["workbench"]);
    assert!(!workbench_usage.status.success());
    let workbench_err = String::from_utf8(workbench_usage.stderr).unwrap();
    assert!(!workbench_err.contains("--sample") && !workbench_err.contains("--seed"));
}
