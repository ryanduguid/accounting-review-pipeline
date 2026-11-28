// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Credential-leak property: no output of a command (files, stdout, stderr or an
//! MCP response) holds a credential-shaped value that appeared in an input. Each
//! fabricated export carries fake credentials in its free-text columns.

#[path = "support/temp.rs"]
mod temp;

#[path = "../../../tests/support/child_profile.rs"]
mod child_profile;

use monthly_close_control_plane::{
    pycsv::{self, DictReader},
    pyjson,
};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Output, Stdio},
};
use temp::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_close-control");
const MARKER: &str = "[REDACTED credential]";

/// Fake credentials of 5 shapes, each as it might be pasted into a memo.
const PLANTED: [&str; 5] = [
    "Bearer Zq7Lm2Xv9Rt4Kp8Wn3Hs6Jd1Fb5Gc0Ya",
    "AKIAQ7XRDW3MFB2LZK5T",
    "Rk9_vT2-mQ8xLp4ZsW7nBc1YdF6hJg3uKe0aPq5oVi8XtN2r",
    "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJmYWJyaWNhdGVkIn0.c2lnbmF0dXJlLWZvci10ZXN0cw",
    "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
];

/// The secret part of each planted value; none may reach an output.
const SECRETS: [&str; 5] = [
    "Zq7Lm2Xv9Rt4Kp8Wn3Hs6Jd1Fb5Gc0Ya",
    "AKIAQ7XRDW3MFB2LZK5T",
    "Rk9_vT2-mQ8xLp4ZsW7nBc1YdF6hJg3uKe0aPq5oVi8XtN2r",
    "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJmYWJyaWNhdGVkIn0.c2lnbmF0dXJlLWZvci10ZXN0cw",
    "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
];

fn example(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join(name)
}

/// Copies an example export to `target`, appending a planted credential to each
/// named column of every row in turn. Returns how many values were planted.
fn plant(name: &str, target: &Path, columns: &[&str]) -> usize {
    let text = fs::read_to_string(example(name)).unwrap();
    let reader = DictReader::new(&text).unwrap();
    let headers = reader.fieldnames.clone().unwrap();
    let header_refs: Vec<&str> = headers.iter().map(String::as_str).collect();
    let mut out = pycsv::write_record(&header_refs);
    let mut planted = 0;
    for row in reader {
        let values: Vec<String> = headers
            .iter()
            .zip(row.unwrap().values)
            .map(|(header, value)| {
                let value = value.unwrap_or_default();
                if columns.contains(&header.as_str()) {
                    planted += 1;
                    format!("{value} {}", PLANTED[planted % PLANTED.len()])
                } else {
                    value
                }
            })
            .collect();
        let refs: Vec<&str> = values.iter().map(String::as_str).collect();
        out += &pycsv::write_record(&refs);
    }
    fs::write(target, out).unwrap();
    assert!(planted >= PLANTED.len(), "{name}: too few rows to plant");
    planted
}

fn run(args: &[&str]) -> Output {
    child_profile::command(BIN).args(args).output().unwrap()
}

/// Every output text: stdout, stderr and each file under the given directories.
fn texts(output: &Output, directories: &[&Path]) -> Vec<(String, String)> {
    let mut found = vec![
        (
            "stdout".to_owned(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
        ),
        (
            "stderr".to_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ),
    ];
    let mut pending: Vec<PathBuf> = directories.iter().map(|d| d.to_path_buf()).collect();
    while let Some(path) = pending.pop() {
        if path.is_dir() {
            pending.extend(fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
        } else if path.is_file() {
            let bytes = fs::read(&path).unwrap();
            found.push((
                path.display().to_string(),
                String::from_utf8_lossy(&bytes).into_owned(),
            ));
        }
    }
    found
}

/// Fails on any secret, or any 12-character prefix of one, in any output.
fn assert_no_secret(label: &str, output: &Output, directories: &[&Path]) {
    assert!(
        matches!(output.status.code(), Some(0 | 2)),
        "{label} refused the planted export: {output:?}"
    );
    for (source, text) in texts(output, directories) {
        for secret in SECRETS {
            assert!(
                !text.contains(&secret[..12]),
                "{label}: {source} holds planted credential {secret}"
            );
        }
    }
}

fn path(value: &Path) -> &str {
    value.to_str().unwrap()
}

#[test]
fn review_pack_and_drivers_redact_and_count_planted_credentials() {
    let temp = TempDir::new();
    let current = temp.join("current.csv");
    let planted = plant("current_trial_balance.csv", &current, &["AccountName"]);
    let pack = temp.join("pack");
    let output = run(&[
        "review",
        "--current",
        path(&current),
        "--prior",
        path(&example("prior_trial_balance.csv")),
        "--mapping",
        path(&example("account_mapping.csv")),
        "--subledger",
        path(&example("subledger_balances.csv")),
        "--review-note",
        path(&example("review_note.json")),
        "--output",
        path(&pack),
    ]);
    assert_no_secret("review", &output, &[&pack]);
    let document =
        pyjson::loads(&fs::read_to_string(pack.join("close-review-pack.json")).unwrap()).unwrap();
    assert_eq!(
        document.at("redacted_credentials").as_plain_int(),
        Some(&planted.into())
    );
    let summary = fs::read_to_string(pack.join("close-summary.md")).unwrap();
    assert!(
        summary.contains(&format!(
            "- Credential-shaped input values redacted: {planted}."
        )),
        "{summary}"
    );
    assert!(summary.contains(MARKER), "{summary}");
    let view = run(&["view", "--pack-dir", path(&pack)]);
    assert_eq!(view.status.code(), Some(0), "{view:?}");
    assert_no_secret("view", &view, &[]);

    let transactions = temp.join("transactions.csv");
    plant(
        "variance_transactions.csv",
        &transactions,
        &["Reference", "Description"],
    );
    let drivers = temp.join("drivers");
    let output = run(&[
        "drivers",
        "--pack-dir",
        path(&pack),
        "--transactions",
        path(&transactions),
        "--currency",
        "AUD",
        "--output",
        path(&drivers),
    ]);
    assert_no_secret("drivers", &output, &[&drivers]);
}

#[test]
fn reconcile_redacts_planted_credentials() {
    let temp = TempDir::new();
    let transactions = temp.join("clearing.csv");
    let mut csv = pycsv::write_record(&[
        "Tenant",
        "AccountID",
        "Currency",
        "TransactionID",
        "Date",
        "Reference",
        "Description",
        "Debit",
        "Credit",
    ]);
    for (index, planted) in PLANTED.iter().enumerate() {
        let id = format!("june{index}");
        let description = format!("Receipt {planted}");
        csv += &pycsv::write_record(&[
            "Demo",
            "clearing",
            "AUD",
            &id,
            "2026-06-30",
            planted,
            &description,
            "20",
            "0",
        ]);
    }
    fs::write(&transactions, csv).unwrap();
    let out = temp.join("out");
    let output = run(&[
        "reconcile",
        "--transactions",
        path(&transactions),
        "--tenant",
        "Demo",
        "--account-id",
        "clearing",
        "--currency",
        "AUD",
        "--period-start",
        "2026-06-01",
        "--period-end",
        "2026-06-30",
        "--opening-balance",
        "0",
        "--closing-balance",
        "100",
        "--output",
        path(&out),
    ]);
    assert_no_secret("reconcile", &output, &[&out]);
}

#[test]
fn listing_commands_redact_planted_credentials() {
    let temp = TempDir::new();
    let file = |name: &str, columns: &[&str]| {
        let target = temp.join(name);
        plant(name, &target, columns);
        target.to_str().unwrap().to_owned()
    };
    let journals = file("journal_entries.csv", &["Reference", "Description"]);
    let drafts = file("prepost_drafts.csv", &["Reference", "Description"]);
    let documents = file("duplicates.csv", &["Supplier", "Reference"]);
    let lines = file("coding_lines.csv", &["Contact"]);
    let register = file("fixed_asset_register.csv", &["Description"]);
    let statement = file("statement.csv", &["Description"]);
    let invoices = file("receivables.csv", &["Customer"]);
    let tb = path(&example("fixed_asset_trial_balance.csv")).to_owned();
    let cases: [(&str, Vec<&str>); 8] = [
        (
            "jet",
            vec![
                "--transactions",
                &journals,
                "--currency",
                "AUD",
                "--period-end",
                "2026-07-31",
            ],
        ),
        (
            "prepost",
            vec![
                "--drafts",
                &drafts,
                "--posted",
                &journals,
                "--currency",
                "AUD",
                "--period-start",
                "2026-08-01",
                "--period-end",
                "2026-08-31",
            ],
        ),
        (
            "duplicates",
            vec![
                "--documents",
                &documents,
                "--currency",
                "AUD",
                "--period-start",
                "2026-09-01",
                "--period-end",
                "2026-09-30",
            ],
        ),
        (
            "coding",
            vec![
                "--lines",
                &lines,
                "--currency",
                "AUD",
                "--period-start",
                "2026-09-01",
                "--period-end",
                "2026-09-30",
            ],
        ),
        (
            "fixed-assets",
            vec![
                "--register",
                &register,
                "--trial-balance",
                &tb,
                "--currency",
                "AUD",
            ],
        ),
        (
            "statement",
            vec!["--statement", &statement, "--currency", "AUD"],
        ),
        (
            "overdue",
            vec![
                "--invoices",
                &invoices,
                "--currency",
                "AUD",
                "--as-at",
                "2026-09-30",
            ],
        ),
        (
            "jet",
            vec![
                "--transactions",
                &drafts,
                "--currency",
                "AUD",
                "--period-end",
                "2026-08-31",
            ],
        ),
    ];
    for (command, args) in cases {
        let mut full = vec![command];
        full.extend(args);
        let output = run(&full);
        assert_no_secret(command, &output, &[]);
    }
}

#[test]
fn mcp_responses_redact_planted_credentials() {
    let temp = TempDir::new();
    let root = temp.join("client");
    fs::create_dir(&root).unwrap();
    plant(
        "journal_entries.csv",
        &root.join("journal_entries.csv"),
        &["Reference", "Description"],
    );
    let mut child = child_profile::command(BIN)
        .arg("mcp")
        .arg(&root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let input = concat!(
        r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"jet","arguments":{"transactions":"journal_entries.csv","currency":"AUD","period_end":"2026-07-31"}}}"#,
        "\n",
    );
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let response = String::from_utf8_lossy(&output.stdout);
    assert!(response.contains(r#""id":1"#), "{output:?}");
    assert!(!response.contains(r#""isError":true"#), "{response}");
    assert_no_secret("mcp", &output, &[]);
}

#[test]
fn an_unplanted_export_reports_no_redaction() {
    let temp = TempDir::new();
    let pack = temp.join("pack");
    let output = run(&[
        "review",
        "--current",
        path(&example("current_trial_balance.csv")),
        "--prior",
        path(&example("prior_trial_balance.csv")),
        "--output",
        path(&pack),
    ]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let document =
        pyjson::loads(&fs::read_to_string(pack.join("close-review-pack.json")).unwrap()).unwrap();
    assert!(document.get("redacted_credentials").is_none());
    let summary = fs::read_to_string(pack.join("close-summary.md")).unwrap();
    assert!(!summary.contains("redacted"), "{summary}");
}

#[test]
fn view_refuses_a_redaction_count_that_is_not_positive() {
    let temp = TempDir::new();
    let current = temp.join("current.csv");
    plant("current_trial_balance.csv", &current, &["AccountName"]);
    let pack = temp.join("pack");
    let output = run(&[
        "review",
        "--current",
        path(&current),
        "--prior",
        path(&example("prior_trial_balance.csv")),
        "--output",
        path(&pack),
    ]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let file = pack.join("close-review-pack.json");
    let json = fs::read_to_string(&file).unwrap();
    for bad in ["0", "\"3\""] {
        let start = json.find("\"redacted_credentials\": ").unwrap() + 24;
        let end = start + json[start..].find(|c: char| !c.is_ascii_digit()).unwrap();
        fs::write(&file, format!("{}{bad}{}", &json[..start], &json[end..])).unwrap();
        let view = run(&["view", "--pack-dir", path(&pack)]);
        assert_eq!(view.status.code(), Some(1), "{bad}: {view:?}");
        assert!(
            String::from_utf8_lossy(&view.stderr)
                .contains("redacted_credentials must be a positive integer"),
            "{bad}: {view:?}"
        );
    }
}

#[test]
fn a_credential_used_as_a_column_heading_is_redacted_from_the_refusal() {
    let temp = TempDir::new();
    let documents = temp.join("documents.csv");
    let text = fs::read_to_string(example("duplicates.csv")).unwrap();
    for (name, header) in [
        ("extra", format!("Amount,Currency,{}", SECRETS[1])),
        ("repeated", format!("Amount,{0},{0}", SECRETS[4])),
    ] {
        let (first, rest) = text.split_once('\n').unwrap();
        let header_line = first.trim_end().replace("Amount,Currency", &header);
        fs::write(&documents, format!("{header_line}\n{rest}")).unwrap();
        let output = run(&[
            "duplicates",
            "--documents",
            path(&documents),
            "--currency",
            "AUD",
            "--period-start",
            "2026-09-01",
            "--period-end",
            "2026-09-30",
        ]);
        assert_eq!(output.status.code(), Some(1), "{name}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(MARKER), "{name}: {stderr}");
        for secret in SECRETS {
            assert!(!stderr.contains(&secret[..12]), "{name}: {stderr}");
        }
    }
}
