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
    classification,
    pycsv::{self, DictReader},
    pyjson::{self, Json},
    sha256,
};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Output, Stdio},
};
use temp::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_close-control");
/// The start of every marker; its number and `]` follow.
const MARKER: &str = "[REDACTED credential ";

/// Fake credentials of 5 shapes: a bearer token, an AWS access key id, a
/// client secret, a JWT and a long hex key. Each is split in the source so no
/// line of this file holds a whole one; none may reach an output.
const SECRETS: [&str; 5] = [
    concat!("Zq7Lm2Xv9Rt4", "Kp8Wn3Hs6Jd1Fb5Gc0Ya"),
    concat!("AK", "IAQ7XRDW3MFB2LZK5T"),
    concat!("Rk9_vT2-mQ8xLp4ZsW7n", "Bc1YdF6hJg3uKe0aPq5oVi8XtN2r"),
    concat!(
        "ey",
        "JhbGciOiJIUzI1NiJ9.",
        "ey",
        "JzdWIiOiJmYWJyaWNhdGVkIn0.c2lnbmF0dXJlLWZvci10ZXN0cw"
    ),
    concat!(
        "9f86d081884c7d659a2f",
        "eaa0c55ad015a3bf4f1b",
        "2b0b822cd15d6c15b0f00a08"
    ),
];

/// Each secret as it might be pasted into a memo.
fn planted(index: usize) -> String {
    let secret = SECRETS[index % SECRETS.len()];
    if index.is_multiple_of(SECRETS.len()) {
        format!("Bearer {secret}")
    } else {
        secret.to_owned()
    }
}

fn example(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join(name)
}

/// Copies an example export to `target`, appending a planted credential to each
/// named column of every row in turn. Returns how many values were planted.
fn plant(name: &str, target: &Path, columns: &[&str]) -> usize {
    plant_with(name, target, columns, &planted)
}

/// [`plant`] with `nth(N)` as the Nth planted value, from 1.
fn plant_with(name: &str, target: &Path, columns: &[&str], nth: &dyn Fn(usize) -> String) -> usize {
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
                    format!("{value} {}", nth(planted))
                } else {
                    value
                }
            })
            .collect();
        let refs: Vec<&str> = values.iter().map(String::as_str).collect();
        out += &pycsv::write_record(&refs);
    }
    fs::write(target, out).unwrap();
    assert!(planted >= SECRETS.len(), "{name}: too few rows to plant");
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

/// Fails on any 12 characters in a row of any secret, in any output's text or
/// file path.
fn assert_no_secret(label: &str, output: &Output, directories: &[&Path]) {
    assert!(
        matches!(output.status.code(), Some(0 | 2)),
        "{label} refused the planted export: {output:?}"
    );
    for (source, text) in texts(output, directories) {
        for (index, secret) in SECRETS.iter().enumerate() {
            for start in 0..=secret.len() - 12 {
                let part = &secret[start..start + 12];
                assert!(
                    !text.contains(part) && !source.contains(part),
                    "{label}: {source} holds part of planted credential {index}"
                );
            }
        }
    }
}

fn path(value: &Path) -> &str {
    value.to_str().unwrap()
}

/// Runs `command` with `args`, split on whitespace; `{file}` becomes `file`.
fn run_with(command: &str, args: &str, file: &Path) -> Output {
    let mut full = vec![command];
    full.extend(
        args.split_whitespace()
            .map(|arg| if arg == "{file}" { path(file) } else { arg }),
    );
    run(&full)
}

/// A review of `current` against the example prior period, written to `pack`.
fn review(current: &Path, pack: &Path) -> Output {
    let prior = example("prior_trial_balance.csv");
    run(&[
        "review",
        "--current",
        path(current),
        "--prior",
        path(&prior),
        "--output",
        path(pack),
    ])
}

#[test]
fn review_pack_redacts_and_counts_planted_credentials() {
    let temp = TempDir::new();
    let current = temp.join("current.csv");
    let planted = plant("current_trial_balance.csv", &current, &["AccountName"]);
    let pack = temp.join("pack");
    let output = review(&current, &pack);
    assert_no_secret("review", &output, &[&pack]);
    let json = fs::read_to_string(pack.join("close-review-pack.json")).unwrap();
    let document = pyjson::loads(&json).unwrap();
    assert_eq!(
        document.at("redacted_credentials").as_plain_int(),
        Some(&planted.into())
    );
    let summary = fs::read_to_string(pack.join("close-summary.md")).unwrap();
    let line = format!("- Credential-shaped input values redacted: {planted}.");
    assert!(summary.contains(&line), "{summary}");
    assert!(summary.contains(MARKER), "{summary}");
    let view = run(&["view", "--pack-dir", path(&pack)]);
    assert_eq!(view.status.code(), Some(0), "{view:?}");
    assert_no_secret("view", &view, &[]);

    let transactions = temp.join("transactions.csv");
    let columns = ["Reference", "Description"];
    plant("variance_transactions.csv", &transactions, &columns);
    let drivers = temp.join("drivers");
    let args = format!(
        "--pack-dir {} --transactions {{file}} --currency AUD --output {}",
        path(&pack),
        path(&drivers)
    );
    let output = run_with("drivers", &args, &transactions);
    assert_no_secret("drivers", &output, &[&drivers]);
}

#[test]
fn reconcile_redacts_planted_credentials() {
    let temp = TempDir::new();
    let transactions = temp.join("clearing.csv");
    let header = "Tenant,AccountID,Currency,TransactionID,Date,Reference,Description,Debit,Credit";
    let mut csv = format!("{header}\r\n");
    for index in 0..SECRETS.len() {
        let planted = planted(index);
        let id = format!("june{index}");
        let description = format!("Receipt {planted}");
        let fields = ["Demo", "clearing", "AUD", id.as_str(), "2026-06-30"];
        let mut record = fields.to_vec();
        record.extend([planted.as_str(), description.as_str(), "20", "0"]);
        csv += &pycsv::write_record(&record);
    }
    fs::write(&transactions, csv).unwrap();
    let out = temp.join("out");
    let args = format!(
        "--transactions {{file}} --tenant Demo --account-id clearing --currency AUD \
         --period-start 2026-06-01 --period-end 2026-06-30 --opening-balance 0 \
         --closing-balance 100 --output {}",
        path(&out)
    );
    let output = run_with("reconcile", &args, &transactions);
    assert_no_secret("reconcile", &output, &[&out]);
}

/// Each listing command, the export it reads and the columns planted in it.
const LISTINGS: [(&str, &[&str], &str); 8] = [
    (
        "journal_entries.csv",
        &["Reference", "Description"],
        "jet --transactions journal_entries.csv --currency AUD --period-end 2026-07-31",
    ),
    (
        "prepost_drafts.csv",
        &["Reference", "Description"],
        "jet --transactions prepost_drafts.csv --currency AUD --period-end 2026-08-31",
    ),
    (
        "prepost_drafts.csv",
        &["Reference", "Description"],
        "prepost --drafts prepost_drafts.csv --posted journal_entries.csv --currency AUD \
         --period-start 2026-08-01 --period-end 2026-08-31",
    ),
    (
        "duplicates.csv",
        &["Supplier", "Reference"],
        "duplicates --documents duplicates.csv --currency AUD --period-start 2026-09-01 \
         --period-end 2026-09-30",
    ),
    (
        "coding_lines.csv",
        &["Contact"],
        "coding --lines coding_lines.csv --currency AUD --period-start 2026-09-01 \
         --period-end 2026-09-30",
    ),
    (
        "fixed_asset_register.csv",
        &["Description"],
        "fixed-assets --register fixed_asset_register.csv \
         --trial-balance fixed_asset_trial_balance.csv --currency AUD",
    ),
    (
        "statement.csv",
        &["Description"],
        "statement --statement statement.csv --currency AUD",
    ),
    (
        "receivables.csv",
        &["Customer"],
        "overdue --invoices receivables.csv --currency AUD --as-at 2026-09-30",
    ),
];

#[test]
fn listing_commands_redact_planted_credentials() {
    let temp = TempDir::new();
    let tb = "fixed_asset_trial_balance.csv";
    fs::copy(example(tb), temp.join(tb)).unwrap();
    for (name, columns, _) in LISTINGS {
        plant(name, &temp.join(name), columns);
    }
    for (_, _, args) in LISTINGS {
        let args: Vec<&str> = args.split_whitespace().collect();
        let output = child_profile::command(BIN)
            .current_dir(&temp.0)
            .args(&args)
            .output()
            .unwrap();
        assert_no_secret(args[0], &output, &[]);
    }
}

/// Starts `mcp` in a fresh directory holding a planted `journal_entries.csv`
/// and asserts its `jet` tool response leaks none of `secrets`.
fn assert_mcp_jet_redacts(
    temp: &TempDir,
    label: &str,
    nth: &dyn Fn(usize) -> String,
    secrets: &[&str],
) {
    let root = temp.join(label);
    fs::create_dir(&root).unwrap();
    let journals = root.join("journal_entries.csv");
    plant_with(
        "journal_entries.csv",
        &journals,
        &["Reference", "Description"],
        nth,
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
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    let response = String::from_utf8_lossy(&output.stdout);
    assert!(response.contains(r#""id":1"#), "{output:?}");
    assert!(!response.contains(r#""isError":true"#), "{response}");
    assert_none_of("mcp", &output, &[], secrets);
}

#[test]
fn mcp_responses_redact_planted_credentials() {
    let temp = TempDir::new();
    assert_mcp_jet_redacts(&temp, "client", &planted, &SECRETS);
}

#[test]
fn an_unplanted_export_reports_no_redaction() {
    let temp = TempDir::new();
    let pack = temp.join("pack");
    let output = review(&example("current_trial_balance.csv"), &pack);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let json = fs::read_to_string(pack.join("close-review-pack.json")).unwrap();
    let document = pyjson::loads(&json).unwrap();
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
    let output = review(&current, &pack);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let file = pack.join("close-review-pack.json");
    let json = fs::read_to_string(&file).unwrap();
    for bad in ["0", "-1", "1.5", "\"3\""] {
        let start = json.find("\"redacted_credentials\": ").unwrap() + 24;
        let end = start + json[start..].find(|c: char| !c.is_ascii_digit()).unwrap();
        fs::write(&file, format!("{}{bad}{}", &json[..start], &json[end..])).unwrap();
        let view = run(&["view", "--pack-dir", path(&pack)]);
        assert_eq!(view.status.code(), Some(1), "{bad}: {view:?}");
        let stderr = String::from_utf8_lossy(&view.stderr);
        let refusal = "redacted_credentials must be a positive integer";
        assert!(stderr.contains(refusal), "{bad}: {view:?}");
    }
}

#[test]
fn a_credential_used_as_a_column_heading_is_redacted_from_the_refusal() {
    let temp = TempDir::new();
    let documents = temp.join("documents.csv");
    let text = fs::read_to_string(example("duplicates.csv")).unwrap();
    let (first, rest) = text.split_once('\n').unwrap();
    for (name, header) in [
        ("extra", format!("Amount,Currency,{}", SECRETS[1])),
        ("repeated", format!("Amount,{0},{0}", SECRETS[4])),
    ] {
        let header_line = first.trim_end().replace("Amount,Currency", &header);
        fs::write(&documents, format!("{header_line}\n{rest}")).unwrap();
        let args = "--documents {file} --currency AUD --period-start 2026-09-01 \
                    --period-end 2026-09-30";
        let output = run_with("duplicates", args, &documents);
        assert_eq!(output.status.code(), Some(1), "{name}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(MARKER), "{name}: {stderr}");
        for secret in SECRETS {
            assert!(!stderr.contains(&secret[..12]), "{name}: {stderr}");
        }
    }
}

#[test]
fn a_credential_in_an_amount_cell_is_redacted_from_the_refusal() {
    let temp = TempDir::new();
    let current = temp.join("current.csv");
    let text = fs::read_to_string(example("current_trial_balance.csv")).unwrap();
    let planted = format!(",\"{}\",0.00,", planted(0));
    fs::write(&current, text.replacen(",15000.00,0.00,", &planted, 1)).unwrap();
    let output = review(&current, &temp.join("pack"));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("has invalid Debit"), "{stderr}");
    assert!(stderr.contains(MARKER), "{stderr}");
    assert!(!stderr.contains(&SECRETS[0][..12]), "{stderr}");
}

/// 2 random-looking journal ids, which are redacted. Each is split in the
/// source.
const JOURNAL_IDS: [&str; 2] = [
    concat!("Zq7Lm2Xv9Rt4Kp8W", "n3Hs6Jd1Fb5Gc0Ya"),
    concat!("Rk9vT2mQ8xLp4ZsW", "7nBc1YdF6hJg3uKe0a"),
];

/// 2 ids of 32 hexadecimal digits, as some ledgers give accounts and
/// journals. Each is split in the source.
const HEX_IDS: [&str; 2] = [
    concat!("9f86d081884c7d659a2f", "eaa0c55ad015"),
    concat!("1a86d081884c7d659a2f", "eaa0c55ad016"),
];

/// A listing with `rows` of (journal, account, debit, credit) on 6 July 2026.
fn journals(rows: &[(usize, &str, &str, &str)]) -> String {
    let header = "Tenant,AccountID,Currency,TransactionID,Date,Reference,Description,Debit,Credit";
    let mut csv = format!("{header}\r\n");
    for &(journal, account, debit, credit) in rows {
        let id = JOURNAL_IDS[journal];
        let tenant = "Varrock Ventures Pty Ltd";
        let fields = [tenant, account, "AUD", id, "2026-07-06", "J", "Fabricated"];
        let mut record = fields.to_vec();
        record.extend([debit, credit]);
        csv += &pycsv::write_record(&record);
    }
    csv
}

/// A listing of 2 journals that share no account: each is out by 10, and
/// merged into one they would balance.
fn unbalanced_journals(temp: &TempDir) -> PathBuf {
    let listing = temp.join("journals.csv");
    let rows = [
        (0, "610", "50.00", "0"),
        (0, "090", "0", "40.00"),
        (1, "110", "40.00", "0"),
        (1, "200", "0", "50.00"),
    ];
    fs::write(&listing, journals(&rows)).unwrap();
    listing
}

/// `text` names both journals by their own markers and neither by its id.
fn assert_distinct(label: &str, text: &str) {
    for (index, id) in JOURNAL_IDS.iter().enumerate() {
        let marker = format!("{MARKER}{}]", index + 1);
        assert!(text.contains(&marker), "{label}: {text}");
        assert!(!text.contains(&id[..12]), "{label}: {text}");
    }
}

fn written(output: &Output, directories: &[&Path]) -> String {
    texts(output, directories)
        .into_iter()
        .map(|(_, text)| text)
        .collect()
}

#[test]
fn jet_tests_each_redacted_journal_on_its_own() {
    let temp = TempDir::new();
    let listing = unbalanced_journals(&temp);
    let args = "--transactions {file} --currency AUD --period-end 2026-07-31";
    let output = run_with("jet", args, &listing);
    let text = written(&output, &[]);
    assert_eq!(
        text.matches("Debits less credits is").count(),
        2,
        "{output:?}"
    );
    assert_distinct("jet", &text);
}

#[test]
fn prepost_blocks_each_unbalanced_redacted_journal() {
    let temp = TempDir::new();
    let listing = unbalanced_journals(&temp);
    let posted = example("journal_entries.csv");
    let args = format!(
        "--drafts {{file}} --posted {} --currency AUD --period-start 2026-07-01 \
         --period-end 2026-07-31",
        path(&posted)
    );
    let output = run_with("prepost", &args, &listing);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let text = written(&output, &[]);
    assert!(text.contains("BLOCKED"), "{text}");
    assert_distinct("prepost", &text);
}

/// 2 rows of one account: merged ids would repeat a TransactionID.
#[test]
fn drivers_keeps_redacted_transaction_ids_apart() {
    let temp = TempDir::new();
    let pack = temp.join("pack");
    review(&example("current_trial_balance.csv"), &pack);
    let variance = fs::read_to_string(example("variance_transactions.csv")).unwrap();
    let variance = variance
        .replacen("AUD,INV-2041,", &format!("AUD,{},", JOURNAL_IDS[0]), 1)
        .replacen("AUD,INV-2042,", &format!("AUD,{},", JOURNAL_IDS[1]), 1);
    let transactions = temp.join("transactions.csv");
    fs::write(&transactions, variance).unwrap();
    let drivers = temp.join("drivers");
    let args = format!(
        "--pack-dir {} --transactions {{file}} --currency AUD --output {}",
        path(&pack),
        path(&drivers)
    );
    let output = run_with("drivers", &args, &transactions);
    assert_no_secret("drivers", &output, &[&drivers]);
    assert_distinct("drivers", &written(&output, &[&drivers]));
}

#[test]
fn reconcile_matches_on_distinct_redacted_transaction_ids() {
    let temp = TempDir::new();
    let clearing = temp.join("clearing.csv");
    let header = "Tenant,AccountID,Currency,TransactionID,Date,Reference,Description,Debit,Credit";
    let mut csv = format!("{header}\r\n");
    for (id, amount) in JOURNAL_IDS.iter().zip(["20", "30"]) {
        let fields = ["Demo", "clearing", "AUD", id, "2026-06-30", "R", "Receipt"];
        let mut record = fields.to_vec();
        record.extend([amount, "0"]);
        csv += &pycsv::write_record(&record);
    }
    fs::write(&clearing, csv).unwrap();
    let out = temp.join("out");
    let args = format!(
        "--transactions {{file}} --tenant Demo --account-id clearing --currency AUD \
         --period-start 2026-06-01 --period-end 2026-06-30 --opening-balance 0 \
         --closing-balance 50 --output {}",
        path(&out)
    );
    let output = run_with("reconcile", &args, &clearing);
    assert_no_secret("reconcile", &output, &[&out]);
    assert_distinct("reconcile", &written(&output, &[&out]));
}

/// The unbalanced listing with journal ids `first` and `second`.
fn listing_with(temp: &TempDir, first: &str, second: &str) -> PathBuf {
    let listing = unbalanced_journals(temp);
    let text = fs::read_to_string(&listing).unwrap();
    let text = text.replace(JOURNAL_IDS[0], first);
    fs::write(&listing, text.replace(JOURNAL_IDS[1], second)).unwrap();
    listing
}

const JET: &str = "--transactions {file} --currency AUD --period-end 2026-07-31";

fn prepost_args() -> String {
    format!(
        "--drafts {{file}} --posted {} --currency AUD --period-start 2026-07-01 \
         --period-end 2026-07-31",
        path(&example("journal_entries.csv"))
    )
}

/// Hexadecimal journal ids stay as written and keep the 2 journals apart.
#[test]
fn hexadecimal_journal_ids_are_kept_and_tested_apart() {
    let temp = TempDir::new();
    let listing = listing_with(&temp, HEX_IDS[0], HEX_IDS[1]);
    let text = written(&run_with("jet", JET, &listing), &[]);
    assert_eq!(text.matches("Debits less credits is").count(), 2, "{text}");
    assert!(HEX_IDS.iter().all(|id| text.contains(id)), "{text}");
    assert!(!text.contains(MARKER), "{text}");
    let output = run_with("prepost", &prepost_args(), &listing);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(written(&output, &[]).contains("BLOCKED"), "{output:?}");
}

/// Marker text typed into an identifier is refused, naming the row and
/// column, so it can never merge with a redacted identifier.
#[test]
fn a_marker_typed_into_an_identifier_is_refused() {
    let temp = TempDir::new();
    let forged = "[REDACTED credential 1]";
    let text = fs::read_to_string(listing_with(&temp, HEX_IDS[0], HEX_IDS[1])).unwrap();
    let tenant = temp.join("tenant.csv");
    fs::write(&tenant, text.replace("Varrock Ventures Pty Ltd", forged)).unwrap();
    let listing = listing_with(&temp, HEX_IDS[0], forged);
    for (file, refusal) in [
        (&listing, "row 4 TransactionID holds a redaction marker"),
        (&tenant, "row 2 Tenant holds a redaction marker"),
    ] {
        for (command, args) in [("jet", JET.to_owned()), ("prepost", prepost_args())] {
            let output = run_with(command, &args, file);
            assert_eq!(output.status.code(), Some(1), "{command}: {output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains(refusal), "{command}: {stderr}");
        }
    }
}

/// Marker text in free text is shown as quoted, never as a marker.
#[test]
fn a_marker_typed_into_free_text_is_quoted() {
    let temp = TempDir::new();
    let current = temp.join("current.csv");
    let text = fs::read_to_string(example("current_trial_balance.csv")).unwrap();
    let forged = ",[REDACTED credential 1] Trade Debtors,";
    fs::write(&current, text.replace(",Trade Debtors,", forged)).unwrap();
    let pack = temp.join("pack");
    let output = review(&current, &pack);
    let text = written(&output, &[&pack]);
    assert!(
        text.contains("[quoted REDACTED credential 1] Trade Debtors"),
        "{text}"
    );
    assert!(!text.contains(MARKER), "{text}");
}

/// The example trial balance `name` with Trade Debtors (110) and Trade
/// Creditors (200) given the ids `ids`, written to `target`.
fn with_account_ids(name: &str, target: &Path, ids: [&str; 2]) {
    let text = fs::read_to_string(example(name)).unwrap();
    let text = text
        .replace(
            ",110,Trade Debtors,",
            &format!(",{},Trade Debtors,", ids[0]),
        )
        .replace(
            ",200,Trade Creditors,",
            &format!(",{},Trade Creditors,", ids[1]),
        );
    fs::write(target, text).unwrap();
}

/// A review pack whose 2 accounts have the ids `ids`, with the current trial
/// balance's rows in reverse order when `reversed`; returns the pack and its
/// current trial balance.
fn pack_with_ids(temp: &TempDir, label: &str, ids: [&str; 2], reversed: bool) -> [PathBuf; 2] {
    let current = temp.join(format!("{label}-current.csv"));
    let prior = temp.join(format!("{label}-prior.csv"));
    with_account_ids("current_trial_balance.csv", &current, ids);
    with_account_ids("prior_trial_balance.csv", &prior, ids);
    if reversed {
        let text = fs::read_to_string(&current).unwrap();
        let mut lines: Vec<&str> = text.lines().collect();
        lines[1..].reverse();
        fs::write(&current, lines.join("\n") + "\n").unwrap();
    }
    let pack = temp.join(format!("{label}-pack"));
    let output = run(&[
        "review",
        "--current",
        path(&current),
        "--prior",
        path(&prior),
        "--output",
        path(&pack),
    ]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    [pack, current]
}

fn drivers_args(pack: &Path, output: &Path) -> String {
    format!(
        "--pack-dir {} --transactions {{file}} --currency AUD --output {}",
        path(pack),
        path(output)
    )
}

/// `drivers` on a later run joins accounts with hexadecimal ids correctly:
/// the transactions belong to Trade Creditors, so Trade Debtors stays
/// unexplained.
#[test]
fn drivers_joins_hexadecimal_account_ids_across_runs() {
    let temp = TempDir::new();
    let [pack, _] = pack_with_ids(&temp, "hex", HEX_IDS, false);
    let variance = fs::read_to_string(example("variance_transactions.csv")).unwrap();
    let transactions = temp.join("transactions.csv");
    let creditors = variance.replace(",110,AUD,", &format!(",{},AUD,", HEX_IDS[1]));
    fs::write(&transactions, creditors).unwrap();
    let drivers = temp.join("drivers");
    let output = run_with("drivers", &drivers_args(&pack, &drivers), &transactions);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let json = fs::read_to_string(drivers.join("variance-drivers.json")).unwrap();
    let document = pyjson::loads(&json).unwrap();
    let accounts = document.at("accounts").as_array().unwrap();
    for (name, id, total, unexplained) in [
        ("Trade Debtors", HEX_IDS[0], "0.00", "12000.00"),
        ("Trade Creditors", HEX_IDS[1], "12000.00", "-21000.00"),
    ] {
        let row = accounts
            .iter()
            .find(|row| row.at("account_name").is_str(name))
            .unwrap();
        assert!(row.at("account_id").is_str(id), "{name}: {json}");
        assert!(row.at("transactions_total").is_str(total), "{name}: {json}");
        assert!(row.at("unexplained").is_str(unexplained), "{name}: {json}");
    }
}

/// A pack whose account id was redacted cannot be joined with a later run:
/// `drivers` and `compare` refuse it.
#[test]
fn drivers_and_compare_refuse_a_pack_keyed_on_a_redacted_account() {
    let temp = TempDir::new();
    let account = pack_with_ids(&temp, "token", JOURNAL_IDS, false);
    // The example exports with a token typed into every Tenant cell.
    let tenant = "Varrock Ventures Pty Ltd";
    let typed = format!("{tenant} token={}", SECRETS[0]);
    let [tenant_current, tenant_prior] = ["current", "prior"].map(|period| {
        let file = temp.join(format!("tenant-{period}.csv"));
        let text = fs::read_to_string(example(&format!("{period}_trial_balance.csv"))).unwrap();
        fs::write(&file, text.replace(tenant, &typed)).unwrap();
        file
    });
    let tenant_pack = temp.join("tenant-pack");
    let output = run(&[
        "review",
        "--current",
        path(&tenant_current),
        "--prior",
        path(&tenant_prior),
        "--output",
        path(&tenant_pack),
    ]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let transactions = example("variance_transactions.csv");
    for [pack, current] in [account, [tenant_pack, tenant_current]] {
        let drivers = drivers_args(&pack, &temp.join("drivers"));
        let compare = format!(
            "--previous-pack {0} --current-pack {0} --previous-tb {{file}} --current-tb {{file}}",
            path(&pack)
        );
        for (command, args, file) in [
            ("drivers", drivers, &transactions),
            ("compare", compare, &current),
        ] {
            let output = run_with(command, &args, file);
            assert_eq!(output.status.code(), Some(1), "{command}: {output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            let refusal = "keys on a redacted tenant or account_id";
            assert!(stderr.contains(refusal), "{command}: {stderr}");
        }
    }
}

/// `compare` keys findings on the account id: with hexadecimal ids kept, the
/// order of a trial balance's rows cannot move a finding to another account.
#[test]
fn compare_matches_hexadecimal_account_ids_whatever_the_row_order() {
    let temp = TempDir::new();
    let [first, first_tb] = pack_with_ids(&temp, "first", HEX_IDS, false);
    let [second, second_tb] = pack_with_ids(&temp, "second", HEX_IDS, true);
    for pack in [&first, &second] {
        let json = fs::read_to_string(pack.join("close-review-pack.json")).unwrap();
        assert!(HEX_IDS.iter().all(|id| json.contains(id)), "{json}");
        assert!(!json.contains(MARKER), "{json}");
    }
    let output = run(&[
        "compare",
        "--previous-pack",
        path(&first),
        "--current-pack",
        path(&second),
        "--previous-tb",
        path(&first_tb),
        "--current-tb",
        path(&second_tb),
    ]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(!stdout.contains("changed"), "{stdout}");
}

/// 10 credentials, each split in the source, and the text that carries each
/// into an export: key names, encodings, a header, a URL, a connection
/// string, a JWT, a PEM block and a provider token.
const TEN: [(&str, &str, &str); 10] = [
    ("PGPASSWORD=", concat!("Hunt", "er22abcXyz9"), ""),
    (
        "Authorization: Basic ",
        concat!("dXNlcjpodW50", "ZXIyMmFiY1h5ejk="),
        "",
    ),
    (
        "secretAccessKey=",
        concat!("wJalrXUtnFEMI/K7MD", "ENG/bPxRfiCYEXAMPLEKEY"),
        "",
    ),
    (
        "callback=%2Fx%3Fa%3D1%26password%3D",
        concat!("Tr0ub4dor", "Quokka77"),
        "%26b%3D2",
    ),
    ("password%253D", concat!("Zebra77", "Quokka88x"), ""),
    (
        "postgres://ledger:",
        concat!("S3cretPass", "word42"),
        "@db.example/x",
    ),
    (
        "id_token ",
        concat!(
            "ey",
            "JhbGciOiJSUzI1NiJ9.ey",
            "JzdWIiOiJsZWRnZXIifQ.ZG96amdOcnlQNEozalZtTkhsMHc1Tl9Y"
        ),
        "",
    ),
    (
        concat!("-----BEGIN PRI", "VATE KEY----- "),
        concat!("MIIEvQIBADANBgkqhkiG9w0B", "AQEFAASCBKcwggSjAgEAAoIBAQC7"),
        concat!(" -----END PRI", "VATE KEY-----"),
    ),
    (
        "",
        concat!("ghp_", "abcdefghijklmnopqrstuvwxyz0123456789"),
        "",
    ),
    (
        "Server=db;Database=ledger;Password=",
        concat!("Hunt;er", "22abcQ"),
        ";Encrypt=true",
    ),
];

fn ten(index: usize) -> String {
    let (before, secret, after) = TEN[index % TEN.len()];
    format!("{before}{secret}{after}")
}

/// Standard base64 of `bytes`, with padding.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let word = chunk
            .iter()
            .enumerate()
            .fold(0u32, |word, (at, &b)| word | u32::from(b) << (16 - 8 * at));
        for at in 0..4 {
            out.push(if at <= chunk.len() {
                ALPHABET[(word >> (18 - 6 * at) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

/// Fails when any output holds a planted credential as written, in base64,
/// percent-encoded, or as any 12 characters of it in a row.
fn assert_none_of_ten(label: &str, output: &Output, directories: &[&Path]) {
    let secrets: Vec<&str> = TEN.iter().map(|(_, secret, _)| *secret).collect();
    assert_none_of(label, output, directories, &secrets);
}

/// [`assert_none_of_ten`] for any `secrets`.
fn assert_none_of(label: &str, output: &Output, directories: &[&Path], secrets: &[&str]) {
    assert!(
        matches!(output.status.code(), Some(0 | 2)),
        "{label} refused the planted export: {output:?}"
    );
    let mut raw = vec![output.stdout.clone(), output.stderr.clone()];
    let mut pending: Vec<PathBuf> = directories.iter().map(|d| d.to_path_buf()).collect();
    while let Some(path) = pending.pop() {
        raw.push(path.to_string_lossy().into_owned().into_bytes());
        if path.is_dir() {
            pending.extend(fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
        } else {
            raw.push(fs::read(&path).unwrap());
        }
    }
    assert!(
        raw.iter().any(|bytes| !bytes.is_empty()),
        "{label} wrote nothing"
    );
    let holds =
        |haystack: &[u8], needle: &[u8]| haystack.windows(needle.len()).any(|w| w == needle);
    for (index, secret) in secrets.iter().enumerate() {
        let percent: String = secret.bytes().map(|b| format!("%{b:02X}")).collect();
        let mut forms = vec![
            base64(secret.as_bytes()),
            percent.clone(),
            percent.to_lowercase(),
        ];
        forms.extend((0..=secret.len() - 12).map(|start| secret[start..start + 12].to_owned()));
        for bytes in &raw {
            for form in &forms {
                assert!(
                    !holds(bytes, form.as_bytes()),
                    "{label}: an output holds planted credential {index} as {form}"
                );
            }
        }
    }
}

#[test]
fn base64_matches_the_standard_alphabet() {
    assert_eq!(base64(b"ledger:x"), "bGVkZ2VyOng=");
    assert_eq!(base64(b"ab"), "YWI=");
    assert_eq!(base64(b"abc"), "YWJj");
}

/// A clearing-account listing whose 10 rows carry the 10 credentials.
fn clearing_with_ten(temp: &TempDir) -> PathBuf {
    let clearing = temp.join("clearing.csv");
    let header = "Tenant,AccountID,Currency,TransactionID,Date,Reference,Description,Debit,Credit";
    let mut csv = format!("{header}\r\n");
    for index in 0..TEN.len() {
        let (id, planted) = (format!("june{index}"), ten(index));
        let fields = ["Demo", "clearing", "AUD", id.as_str(), "2026-06-30"];
        let mut record = fields.to_vec();
        record.extend([planted.as_str(), planted.as_str(), "10", "0"]);
        csv += &pycsv::write_record(&record);
    }
    fs::write(&clearing, csv).unwrap();
    clearing
}

/// Every command that writes files, run on exports carrying all 10
/// credentials, writes none of them.
#[test]
fn no_output_file_holds_any_of_ten_planted_credentials() {
    let temp = TempDir::new();
    let (current, prior) = (temp.join("current.csv"), temp.join("prior.csv"));
    plant_with(
        "current_trial_balance.csv",
        &current,
        &["AccountName"],
        &ten,
    );
    let offset = |index| ten(index + 7);
    plant_with("prior_trial_balance.csv", &prior, &["AccountName"], &offset);
    let transactions = temp.join("transactions.csv");
    let columns = ["Reference", "Description"];
    plant_with("variance_transactions.csv", &transactions, &columns, &ten);
    let clearing = clearing_with_ten(&temp);
    for command in ["review", "workbench"] {
        let pack = temp.join(command);
        let output = run(&[
            command,
            "--current",
            path(&current),
            "--prior",
            path(&prior),
            "--output",
            path(&pack),
        ]);
        assert_none_of_ten(command, &output, &[&pack]);
    }
    let pack = temp.join("review");
    assert_none_of_ten("view", &run(&["view", "--pack-dir", path(&pack)]), &[]);
    let drivers = temp.join("drivers");
    let output = run_with("drivers", &drivers_args(&pack, &drivers), &transactions);
    assert_none_of_ten("drivers", &output, &[&drivers]);
    let out = temp.join("reconcile");
    let args = format!(
        "--transactions {{file}} --tenant Demo --account-id clearing --currency AUD \
         --period-start 2026-06-01 --period-end 2026-06-30 --opening-balance 0 \
         --closing-balance 100 --output {}",
        path(&out)
    );
    let output = run_with("reconcile", &args, &clearing);
    assert_none_of_ten("reconcile", &output, &[&out]);
}

/// Credentials as a person types them into a ledger, each value split in the
/// source: a key name of several words, or a short one.
const TYPED: [(&str, &str); 7] = [
    ("API key: ", concat!("Qk4vTz81", "mBx2")),
    ("Secret key: ", concat!("Dingo88", "lime")),
    ("ATO portal PW: ", concat!("Wombat77", "plum")),
    ("passcode: ", concat!("9041", "7733")),
    ("card PIN: ", concat!("48", "21")),
    ("pass: ", concat!("Numbat55", "fig")),
    ("Xero API key = ", concat!("Kp8Wn3Hs", "6Jd1")),
];

/// Every pack file and the view of a review whose account names end in typed
/// credentials hold none of them, and the pack counts each.
#[test]
fn typed_key_names_are_redacted_from_every_pack_file() {
    let temp = TempDir::new();
    let current = temp.join("current.csv");
    let typed = |index: usize| {
        let (name, value) = TYPED[(index - 1) % TYPED.len()];
        format!("{name}{value}")
    };
    let planted = plant_with(
        "current_trial_balance.csv",
        &current,
        &["AccountName"],
        &typed,
    );
    assert_eq!(planted, TYPED.len());
    let pack = temp.join("pack");
    let output = review(&current, &pack);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let view = run(&["view", "--pack-dir", path(&pack)]);
    for output in [&output, &view] {
        for (source, text) in texts(output, &[&pack]) {
            for (name, value) in TYPED {
                let typed = format!("{name}{value}");
                assert!(!text.contains(&typed), "{source} holds {typed}");
                assert!(
                    value.len() < 8 || !text.contains(value),
                    "{source} holds {value}"
                );
            }
        }
    }
    let json = fs::read_to_string(pack.join("close-review-pack.json")).unwrap();
    let document = pyjson::loads(&json).unwrap();
    let count = document.at("redacted_credentials").as_plain_int();
    assert_eq!(count, Some(&TYPED.len().into()), "{json}");
}

/// The example classification with transaction `software-1` given the id
/// `transaction`, and the software lines recoded to account `target` when it
/// is given.
fn classified(temp: &TempDir, label: &str, transaction: &str, target: Option<&str>) -> Json {
    let folder = example("classification");
    let source = fs::read_to_string(folder.join("transactions.csv")).unwrap();
    let source = source.replace(",software-1,", &format!(",{transaction},"));
    let current = target.map_or_else(
        || source.clone(),
        |target| {
            source
                .replace(",610,AUD,software-", &format!(",{target},AUD,software-"))
                .replace(
                    &format!(",610,AUD,{transaction},"),
                    &format!(",{target},AUD,{transaction},"),
                )
        },
    );
    let evidence = fs::read_to_string(folder.join("coding-evidence.json")).unwrap();
    let mut evidence = pyjson::loads(&evidence).unwrap();
    evidence.set("original_sha256", Json::str(&sha256(source.as_bytes())));
    evidence.set("current_sha256", Json::str(&sha256(current.as_bytes())));
    let Json::Object(members) = &mut evidence else {
        panic!("object")
    };
    let (_, Json::Array(rows)) = members
        .iter_mut()
        .find(|(name, _)| name.is("expectations"))
        .unwrap()
    else {
        panic!("expectations")
    };
    for row in rows {
        if row.at("transaction_id").is_str("software-1") {
            row.set("transaction_id", Json::str(transaction));
        }
        // The software lines are the ones expected in account 620.
        if let Some(target) = target.filter(|_| row.at("expected_account_id").is_str("620")) {
            row.set("current_account_id", Json::str(target));
            row.set("expected_account_id", Json::str(target));
        }
    }
    let paths = ["original.csv", "current.csv", "evidence.json"]
        .map(|name| temp.join(format!("{label}-{name}")));
    fs::write(&paths[0], &source).unwrap();
    fs::write(&paths[1], &current).unwrap();
    fs::write(&paths[2], pyjson::pretty(&evidence)).unwrap();
    classification::classify(&paths[0], &paths[1], &paths[2], "AUD").unwrap()
}

/// The status of `result`, each item as JSON text with the hexadecimal ids
/// read as `software-1` and `620`, in order, and how many current lines are
/// unmatched.
fn outcome(result: &Json) -> (String, Vec<String>, usize) {
    let status = result.at("status").as_pystr().unwrap().to_utf8().unwrap();
    let mut items: Vec<String> = result
        .at("items")
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            pyjson::canonical(item)
                .replace(HEX_IDS[0], "software-1")
                .replace(HEX_IDS[1], "620")
        })
        .collect();
    items.sort();
    let unmatched = result.at("unmatched_current").as_array().unwrap().len();
    (status, items, unmatched)
}

/// `classify` joins its coding evidence to the listing on a 32-hexadecimal
/// transaction or account id as it does on a plain one.
#[test]
fn classify_joins_hexadecimal_ids_as_plain_ones() {
    let temp = TempDir::new();
    for (label, plain_target, hex_target) in [
        ("as-coded", None, None),
        ("recoded", Some("620"), Some(HEX_IDS[1])),
    ] {
        let plain = classified(&temp, &format!("{label}-plain"), "software-1", plain_target);
        let hex = classified(&temp, &format!("{label}-hex"), HEX_IDS[0], hex_target);
        assert_eq!(outcome(&hex), outcome(&plain), "{label}");
    }
    let (status, items, unmatched) =
        outcome(&classified(&temp, "check", HEX_IDS[0], Some(HEX_IDS[1])));
    assert_eq!((status.as_str(), items.len(), unmatched), ("PASS", 24, 0));
}

/// The `--equity-currency-evidence` text is shown in the pack and summary, so
/// it passes through the redactor too.
#[test]
fn equity_currency_evidence_is_redacted() {
    let temp = TempDir::new();
    let (current, prior) = (
        example("current_trial_balance.csv"),
        example("prior_trial_balance.csv"),
    );
    let digest = |path: &Path| sha256(&fs::read(path).unwrap());
    let schedule = temp.join("equity.json");
    fs::write(
        &schedule,
        format!(
            r#"{{"schema_version":1,"tenant":"Varrock Ventures Pty Ltd","opening_date":"2026-06-30",
            "closing_date":"2026-07-31","currency":"AUD","basis":"ledger_equity",
            "prior_source_sha256":"{}","current_source_sha256":"{}",
            "equity_account_ids":["900"],"complete":true,"movements":[]}}"#,
            digest(&prior),
            digest(&current)
        ),
    )
    .unwrap();
    let pack = temp.join("pack");
    let evidence = format!("FX memo, portal {}", planted(0));
    let output = run(&[
        "review",
        "--current",
        path(&current),
        "--prior",
        path(&prior),
        "--equity-schedule",
        path(&schedule),
        "--equity-currency",
        "AUD",
        "--equity-currency-evidence",
        &evidence,
        "--output",
        path(&pack),
    ]);
    assert_no_secret("review", &output, &[&pack]);
    let summary = fs::read_to_string(pack.join("close-summary.md")).unwrap();
    assert!(
        summary.contains("FX memo, portal Bearer [REDACTED credential"),
        "{summary}"
    );
}

/// Base64url of `bytes`, unpadded, as a JWT segment.
fn base64url(bytes: &[u8]) -> String {
    let text = base64(bytes).replace('+', "-").replace('/', "_");
    text.trim_end_matches('=').to_owned()
}

/// A fabricated Xero access token in Xero's format: an RS256 JWT of a header
/// with `kid`, `typ` and `x5t`, Xero's claims, and a 256-byte signature. It is
/// built at run time, so no line of this file holds it.
fn xero_access_token() -> String {
    let header = concat!(
        r#"{"alg":"RS256","kid":"#,
        r#""1CAF8E66772D6DC028D6726FD0261581570EFC19","typ":"JWT","x5t":"#,
        r#""HK-OZncnbcAo1nJv0CYVgVcO_Bk"}"#,
    );
    let claims = concat!(
        r#"{"nbf":1796088000,"exp":1796089800,"iss":"https://identity.xero.com","#,
        r#""aud":"https://identity.xero.com/resources","client_id":"#,
        r#""0123456789ABCDEF0123456789ABCDEF","sub":"#,
        r#""c4f8a0d2e1b34f6a8d7c9e5b3a1f2d4c","authentication_event_id":"#,
        r#""7d1e9b3a-5c2f-4e8a-9b6d-0f3a2c1e4d5b","xero_userid":"#,
        r#""5e2c8a1b9d3f4a6c8b7e0d1f2a3b4c5d","global_session_id":"#,
        r#""a1b2c3d4e5f60718293a4b5c6d7e8f90","jti":"#,
        r#""F0E1D2C3B4A5968778695A4B3C2D1E0F","scope":"#,
        r#"["accounting.transactions.read","accounting.reports.read","offline_access"]}"#,
    );
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let signature: Vec<u8> = (0..256)
        .map(|_| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 56) as u8
        })
        .collect();
    format!(
        "{}.{}.{}",
        base64url(header.as_bytes()),
        base64url(claims.as_bytes()),
        base64url(&signature)
    )
}

/// The token as it is pasted into a ledger: bare, as a bearer header, as a
/// `token.json` fragment and as a query parameter.
fn xero_shaped(token: &str, index: usize) -> String {
    match index % 4 {
        0 => token.to_owned(),
        1 => format!("Bearer {token}"),
        2 => format!(r#"{{"access_token":"{token}","expires_in":1800}}"#),
        _ => format!("https://api.xero.com/api.xro/2.0/Reports?access_token={token}"),
    }
}

/// Writes a clearing-account listing whose 4 rows carry the Xero token forms.
fn write_xero_clearing_csv(clearing: &Path, shaped: &dyn Fn(usize) -> String) {
    let header = "Tenant,AccountID,Currency,TransactionID,Date,Reference,Description,Debit,Credit";
    let mut csv = format!("{header}\r\n");
    for index in 0..4 {
        let (id, text) = (format!("june{index}"), shaped(index));
        let fields = ["Demo", "clearing", "AUD", id.as_str(), "2026-06-30"];
        let mut record = fields.to_vec();
        record.extend([text.as_str(), text.as_str(), "10", "0"]);
        csv += &pycsv::write_record(&record);
    }
    fs::write(clearing, csv).unwrap();
}

/// Checks the refusal of an amount cell holding the token leaks no part of it.
fn assert_xero_refusal_redacts(temp: &TempDir, token: &str) {
    let refused_input = temp.join("refused-current.csv");
    let text = fs::read_to_string(example("current_trial_balance.csv")).unwrap();
    let cell = format!(",\"{token}\",0.00,");
    fs::write(&refused_input, text.replacen(",15000.00,0.00,", &cell, 1)).unwrap();
    let output = review(&refused_input, &temp.join("refused"));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("has invalid Debit"), "{stderr}");
    assert!(stderr.contains(MARKER), "{stderr}");
    for start in 0..=token.len() - 12 {
        assert!(!stderr.contains(&token[start..start + 12]), "{stderr}");
    }
}

/// Prepares planted trial balances, variance transactions and clearing rows
/// carrying the Xero token forms, returning `[current, prior, transactions, clearing]`
/// and the total credentials planted in the 2 trial balances.
fn prepare_xero_inputs(temp: &TempDir, shaped: &dyn Fn(usize) -> String) -> ([PathBuf; 4], usize) {
    let current = temp.join("current.csv");
    let prior = temp.join("prior.csv");
    let transactions = temp.join("transactions.csv");
    let clearing = temp.join("clearing.csv");
    let current_planted = plant_with(
        "current_trial_balance.csv",
        &current,
        &["AccountName"],
        shaped,
    );
    let offset = |index| shaped(index + 1);
    let prior_planted = plant_with("prior_trial_balance.csv", &prior, &["AccountName"], &offset);
    plant_with(
        "variance_transactions.csv",
        &transactions,
        &["Reference", "Description"],
        shaped,
    );
    write_xero_clearing_csv(&clearing, shaped);
    (
        [current, prior, transactions, clearing],
        current_planted + prior_planted,
    )
}

/// Runs `drivers` and `reconcile` against planted Xero inputs and checks no secret leaks.
fn assert_xero_downstream_redacts(
    temp: &TempDir,
    pack: &Path,
    transactions: &Path,
    clearing: &Path,
    secrets: &[&str],
) {
    let drivers = temp.join("drivers");
    let output = run_with("drivers", &drivers_args(pack, &drivers), transactions);
    assert_none_of("drivers", &output, &[&drivers], secrets);
    let out = temp.join("reconcile");
    let args = format!(
        "--transactions {{file}} --tenant Demo --account-id clearing --currency AUD \
         --period-start 2026-06-01 --period-end 2026-06-30 --opening-balance 0 \
         --closing-balance 100 --output {}",
        path(&out)
    );
    let output = run_with("reconcile", &args, clearing);
    assert_none_of("reconcile", &output, &[&out], secrets);
}

/// A fake Xero access token planted in free text of every input reaches no
/// pack file, report, log, MCP response or error output of any command.
#[test]
fn a_xero_access_token_reaches_no_pack_file_report_log_or_error() {
    let token = xero_access_token();
    assert!(token.len() > 900 && token.matches('.').count() == 2);
    let secrets = [token.as_str()];
    let shaped = |index: usize| xero_shaped(&token, index);
    let temp = TempDir::new();
    let ([current, prior, transactions, clearing], total) = prepare_xero_inputs(&temp, &shaped);
    for command in ["review", "workbench"] {
        let pack = temp.join(command);
        let output = run(&[
            command,
            "--current",
            path(&current),
            "--prior",
            path(&prior),
            "--output",
            path(&pack),
        ]);
        assert_none_of(command, &output, &[&pack], &secrets);
    }
    let pack = temp.join("review");
    let json = fs::read_to_string(pack.join("close-review-pack.json")).unwrap();
    let document = pyjson::loads(&json).unwrap();
    assert_eq!(
        document.at("redacted_credentials").as_plain_int(),
        Some(&total.into()),
        "{json}"
    );
    let view = run(&["view", "--pack-dir", path(&pack)]);
    assert_none_of("view", &view, &[], &secrets);
    assert_xero_downstream_redacts(&temp, &pack, &transactions, &clearing, &secrets);
    assert_mcp_jet_redacts(&temp, "mcp-xero", &shaped, &secrets);
    assert_xero_refusal_redacts(&temp, &token);
}
