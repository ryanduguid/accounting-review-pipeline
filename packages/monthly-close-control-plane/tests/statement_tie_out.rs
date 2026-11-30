// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! `close-control statement`, run on the fabricated example statement as a
//! reviewer would.

#[path = "../../../tests/support/child_profile.rs"]
mod child_profile;

use monthly_close_control_plane::pyjson::{self, Json};
use std::{path::PathBuf, process::Output};

const BIN: &str = env!("CARGO_BIN_EXE_close-control");

fn example() -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples/statement.csv")
        .to_str()
        .unwrap()
        .to_owned()
}

fn statement(args: &[&str]) -> Output {
    child_profile::command(BIN)
        .arg("statement")
        .args(args)
        .output()
        .unwrap()
}

fn text(value: &Json, key: &str) -> String {
    value.at(key).as_pystr().unwrap().to_utf8().unwrap()
}

#[test]
fn the_example_statement_lists_its_running_balance_break_and_exits_2() {
    let output = statement(&["--statement", &example(), "--currency", "AUD"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let result = pyjson::loads(&String::from_utf8(output.stdout).unwrap()).unwrap();
    assert_eq!(text(&result, "status"), "REVIEW");
    assert_eq!(
        text(&result, "account"),
        "Varrock Ventures operating account"
    );
    assert_eq!(result.at("page_count").as_plain_int(), Some(&2.into()));
    assert_eq!(result.at("line_count").as_plain_int(), Some(&5.into()));
    assert_eq!(text(&result, "opening_balance"), "12000.00");
    assert_eq!(text(&result, "closing_balance"), "10010.00");
    let listed: Vec<_> = result
        .at("findings")
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (text(f, "code"), text(f, "expected"), text(f, "difference")))
        .collect();
    assert_eq!(
        listed,
        [(
            "STATEMENT_RUNNING_BREAK".into(),
            "14205.00".into(),
            "-180.00".into()
        )]
    );
}

#[test]
fn a_missing_statement_or_bad_currency_exits_1() {
    for args in [
        ["--statement", "no-such-statement.csv", "--currency", "AUD"],
        ["--statement", &example(), "--currency", "NZD"],
    ] {
        let output = statement(&args);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty());
    }
}

/// A fresh directory under the system temporary directory holding a
/// fabricated one-page statement that ties.
fn tied_statement(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "closecontrol-statement-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("statement.csv"),
        "Account,Page,Kind,Date,Description,Amount,Balance,Currency\n\
         Fabricated cheque account,1,OPENING,2026-10-01,Opening balance,,500.00,AUD\n\
         Fabricated cheque account,1,LINE,2026-10-03,Customer receipt,120.00,620.00,AUD\n\
         Fabricated cheque account,1,LINE,2026-10-14,\"Fee, monthly\",-170.00,450.00,AUD\n\
         Fabricated cheque account,1,CLOSING,2026-10-31,Closing balance,,450.00,AUD\n",
    )
    .unwrap();
    dir
}

#[test]
fn a_tied_statement_is_written_for_xero_and_exits_0() {
    let dir = tied_statement("tied");
    let input = dir.join("statement.csv");
    let output = dir.join("out");
    let args = [
        "--statement",
        input.to_str().unwrap(),
        "--currency",
        "AUD",
        "--opening",
        "500.00",
        "--closing=450.00",
        "--output",
        output.to_str().unwrap(),
    ];
    let first = statement(&args);
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    let result = pyjson::loads(&String::from_utf8(first.stdout).unwrap()).unwrap();
    assert_eq!(text(&result, "status"), "PASS");
    assert!(text(&result, "xero_csv").ends_with("xero-statement.csv"));
    assert!(matches!(result.at("xero_csv_note"), Json::Null));
    assert_eq!(
        std::fs::read_to_string(output.join("xero-statement.csv")).unwrap(),
        "Date,Amount,Description\r\n03/10/2026,120.00,Customer receipt\r\n14/10/2026,-170.00,\"Fee, monthly\"\r\n"
    );
    let again = statement(&args);
    assert_eq!(again.status.code(), Some(1), "{again:?}");
    assert!(again.stdout.is_empty());
    assert!(
        String::from_utf8(again.stderr)
            .unwrap()
            .contains("Output already exists")
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_statement_that_does_not_tie_writes_nothing_and_exits_2() {
    let dir = tied_statement("untied");
    let input = dir.join("statement.csv");
    let output = dir.join("out");
    let cases = [
        [example(), "500.00".into()],
        [input.to_str().unwrap().into(), "450.01".into()],
    ];
    for [statement_path, closing] in cases {
        let run = statement(&[
            "--statement",
            &statement_path,
            "--currency",
            "AUD",
            "--closing",
            &closing,
            "--output",
            output.to_str().unwrap(),
        ]);
        assert_eq!(run.status.code(), Some(2), "{run:?}");
        let result = pyjson::loads(&String::from_utf8(run.stdout).unwrap()).unwrap();
        assert_eq!(text(&result, "status"), "REVIEW");
        assert!(matches!(result.at("xero_csv"), Json::Null));
        assert_eq!(
            text(&result, "xero_csv_note"),
            "The statement lists findings, so no file was written."
        );
        assert!(!output.exists());
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Runs the tied statement in `dir` with `--closing` and `--output`.
fn run_into(dir: &std::path::Path, closing: &str, output: &std::path::Path) -> Output {
    statement(&[
        "--statement",
        dir.join("statement.csv").to_str().unwrap(),
        "--currency",
        "AUD",
        "--closing",
        closing,
        "--output",
        output.to_str().unwrap(),
    ])
}

fn assert_refused(run: &Output, message: &str) {
    assert_eq!(run.status.code(), Some(1), "{run:?}");
    assert!(run.stdout.is_empty(), "{run:?}");
    assert!(
        String::from_utf8_lossy(&run.stderr).contains(message),
        "{run:?}"
    );
}

#[test]
fn an_untied_run_into_an_earlier_runs_directory_is_refused_before_review() {
    let dir = tied_statement("reused");
    let output = dir.join("out");
    assert_eq!(run_into(&dir, "450.00", &output).status.code(), Some(0));
    let written = std::fs::read(output.join("xero-statement.csv")).unwrap();
    for closing in ["450.01", "450.00"] {
        assert_refused(&run_into(&dir, closing, &output), "Output already exists");
    }
    assert_eq!(
        std::fs::read_dir(&output).unwrap().count(),
        1,
        "only the first run's file"
    );
    assert_eq!(
        std::fs::read(output.join("xero-statement.csv")).unwrap(),
        written
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_output_inside_a_checkout_or_on_a_file_is_refused_whatever_the_result() {
    let dir = tied_statement("refused-output");
    std::fs::create_dir_all(dir.join("checkout/.git")).unwrap();
    std::fs::write(dir.join("file.txt"), "unrelated\n").unwrap();
    for closing in ["450.01", "450.00"] {
        assert_refused(
            &run_into(&dir, closing, &dir.join("checkout/out")),
            "version-control checkout",
        );
        assert!(!dir.join("checkout/out").exists());
        assert_refused(
            &run_into(&dir, closing, &dir.join("file.txt")),
            "Output already exists",
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("file.txt")).unwrap(),
            "unrelated\n"
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_missing_output_parent_is_created_and_a_statement_with_no_lines_passes_unwritten() {
    let dir = tied_statement("parents");
    let nested = dir.join("missing/deeper/out");
    let run = run_into(&dir, "450.00", &nested);
    assert_eq!(run.status.code(), Some(0), "{run:?}");
    assert_eq!(
        std::fs::read_dir(&nested).unwrap().count(),
        1,
        "no temporary file left"
    );
    assert!(nested.join("xero-statement.csv").is_file());
    std::fs::write(
        dir.join("statement.csv"),
        "Account,Page,Kind,Date,Description,Amount,Balance,Currency\n\
         Fabricated cheque account,1,OPENING,2026-10-01,Opening balance,,500.00,AUD\n\
         Fabricated cheque account,1,CLOSING,2026-10-31,Closing balance,,500.00,AUD\n",
    )
    .unwrap();
    let empty = dir.join("empty");
    let run = run_into(&dir, "500.00", &empty);
    assert_eq!(run.status.code(), Some(0), "{run:?}");
    let result = pyjson::loads(&String::from_utf8(run.stdout).unwrap()).unwrap();
    assert_eq!(text(&result, "status"), "PASS");
    assert_eq!(result.at("line_count").as_plain_int(), Some(&0.into()));
    assert!(matches!(result.at("xero_csv"), Json::Null));
    assert_eq!(
        text(&result, "xero_csv_note"),
        "The statement has no lines, so Xero has nothing to import and no file was written."
    );
    assert!(!empty.exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn an_unwritable_or_dangling_output_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tied_statement("unwritable");
    let sealed = dir.join("sealed");
    std::fs::create_dir(&sealed).unwrap();
    std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o500)).unwrap();
    // A privileged user creates directories anywhere, so nothing is refused.
    let privileged = std::fs::create_dir(sealed.join("probe")).is_ok();
    let run = run_into(&dir, "450.00", &sealed.join("out"));
    std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o700)).unwrap();
    if !privileged {
        assert_refused(&run, "Permission denied");
        assert!(!sealed.join("out").exists());
    }
    let link = dir.join("link");
    std::os::unix::fs::symlink(dir.join("target"), &link).unwrap();
    for closing in ["450.01", "450.00"] {
        assert_refused(&run_into(&dir, closing, &link), "Output already exists");
        assert!(!dir.join("target").exists());
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_malformed_stated_balance_exits_1() {
    let output = statement(&[
        "--statement",
        &example(),
        "--currency",
        "AUD",
        "--opening",
        "-0.00",
    ]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("--opening must be an amount")
    );
}

#[test]
fn help_names_every_option() {
    let output = statement(&["--help"]);
    assert_eq!(output.status.code(), Some(0));
    let help = String::from_utf8(output.stdout)
        .unwrap()
        .replace("\r\n", "\n");
    assert_eq!(help, include_str!("../src/help/statement-help.txt"));
}
