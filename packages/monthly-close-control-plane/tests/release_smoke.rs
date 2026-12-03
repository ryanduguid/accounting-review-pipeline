// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Release-binary smoke. CI runs it with `cargo test --release --test
//! release_smoke` on the default features and `ACCOUNTING_REVIEW_SOURCE_COMMIT`
//! set to the commit it builds, running every command against fabricated
//! files from an empty directory.

use monthly_close_control_plane::report::SOURCE_COMMIT;
use std::path::Path;
use std::process::Command;

/// Runs `close-control` in `dir` with `line`'s words, `@` naming the examples
/// directory, and requires exit `code`.
fn exits(dir: &Path, code: i32, line: &str) {
    let examples = concat!(env!("CARGO_MANIFEST_DIR"), "/examples");
    let words = line
        .split_whitespace()
        .map(|word| word.replace('@', examples));
    let binary = env!("CARGO_BIN_EXE_close-control");
    let output = Command::new(binary)
        .args(words)
        .current_dir(dir)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(code), "{line}: {output:?}");
}

/// The producer block's commit, read from a review pack.
fn producer_commit(pack: &str) -> &str {
    let rest = &pack[pack.find("\"producer\"").unwrap()..];
    let rest = &rest[rest.find("\"commit\"").unwrap() + "\"commit\"".len()..];
    rest.split('"').nth(1).unwrap()
}

#[test]
fn every_command_runs_from_an_empty_directory() {
    let dir = std::env::temp_dir().join(format!("mccp-release-smoke-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let binary = env!("CARGO_BIN_EXE_close-control");
    let version = Command::new(binary).arg("--version").output().unwrap();
    assert_eq!(
        String::from_utf8(version.stdout).unwrap().trim_end(),
        "close-control 1.2.0"
    );

    for (command, output) in [("review", "pack"), ("workbench", "workbench")] {
        let line = format!(
            "{command} --current @/current_trial_balance.csv --prior @/prior_trial_balance.csv \
             --mapping @/account_mapping.csv --subledger @/subledger_balances.csv --absolute-threshold 10000 \
             --percentage-threshold 0.10 --review-note @/review_note.json --output {output}"
        );
        exits(&dir, 2, &line);
    }
    exits(&dir, 0, "view --pack-dir pack");
    let pack = std::fs::read_to_string(dir.join("pack/close-review-pack.json")).unwrap();
    let expected = std::env::var("ACCOUNTING_REVIEW_SOURCE_COMMIT")
        .unwrap_or_else(|_| SOURCE_COMMIT.to_owned());
    assert_eq!(producer_commit(&pack), expected);
    exits(
        &dir,
        0,
        "queue --pack-dir pack --pack-dir workbench --status REVIEW",
    );
    exits(
        &dir,
        0,
        "compare --previous-pack pack --current-pack pack --previous-tb @/current_trial_balance.csv \
         --current-tb @/current_trial_balance.csv",
    );
    reports_that_hold_for_review(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The commands that write a report needing review exit 2.
fn reports_that_hold_for_review(dir: &Path) {
    exits(
        dir,
        2,
        "reconcile --transactions @/clearing-june.csv --tenant Demo --account-id clearing --currency AUD \
         --period-start 2026-06-01 --period-end 2026-06-30 --opening-balance 0 --closing-balance 100 \
         --output clearing",
    );
    exits(
        dir,
        2,
        "drivers --pack-dir pack --transactions @/variance_transactions.csv --currency AUD --top 1 --output drivers",
    );
    exits(
        dir,
        2,
        "classify --original-transactions @/classification/transactions.csv \
         --current-transactions @/classification/transactions.csv \
         --coding-evidence @/classification/coding-evidence.json --currency AUD",
    );
    for kind in ["expenses", "migration", "interentity"] {
        exits(
            dir,
            2,
            &format!("schedule --kind {kind} --input @/schedules/{kind}.json"),
        );
    }
    for file in [
        "clearing/review.html",
        "clearing/carry-forward.json",
        "drivers/variance-drivers.csv",
    ] {
        assert!(dir.join(file).is_file(), "{file}");
    }
    let drivers = std::fs::read_to_string(dir.join("drivers/variance-drivers.json")).unwrap();
    assert_eq!(
        drivers.matches("\"variance_explanation\"").count(),
        drivers.matches("\"movement\"").count()
    );
    // The fabricated pack runs from June into July, so each account carries the
    // conditional reset note, and a covered account still says so.
    assert_eq!(
        drivers.matches("crosses a financial year start").count(),
        drivers.matches("\"movement\"").count(),
        "{drivers}"
    );
    assert!(
        drivers.contains("which equals the movement of"),
        "{drivers}"
    );
}
