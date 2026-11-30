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
        assert!(!output.exists());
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
