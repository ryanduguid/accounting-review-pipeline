// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Release-binary smoke. CI runs it with `cargo test --release --test
//! release_smoke` on the default features and `ACCOUNTING_REVIEW_SOURCE_COMMIT`
//! set to the commit it builds, from an empty directory.

use review_ready_gate::report::SOURCE_COMMIT;
use std::path::Path;
use std::process::{Command, Output};

/// Runs `review-ready` in `dir` with `line`'s words, `@` naming the examples
/// directory, then `extra`.
fn review_ready(dir: &Path, line: &str, extra: &[&str]) -> Output {
    let examples = concat!(env!("CARGO_MANIFEST_DIR"), "/examples");
    let words = line
        .split_whitespace()
        .map(|word| word.replace('@', examples));
    let binary = env!("CARGO_BIN_EXE_review-ready");
    Command::new(binary)
        .args(words)
        .args(extra)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn exits(dir: &Path, code: i32, line: &str) {
    let output = review_ready(dir, line, &[]);
    assert_eq!(output.status.code(), Some(code), "{line}: {output:?}");
}

/// The first string value of `key` after `after`, read from a JSON document.
fn value_after<'a>(json: &'a str, after: &str, key: &str) -> &'a str {
    let rest = &json[json.find(after).unwrap()..];
    let rest = &rest[rest.find(&format!("\"{key}\"")).unwrap() + key.len() + 2..];
    rest.split('"').nth(1).unwrap()
}

#[test]
fn native_commands_run_from_an_empty_directory() {
    let dir = std::env::temp_dir().join(format!("rrg-release-smoke-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let version = review_ready(&dir, "--version", &[]);
    assert_eq!(
        String::from_utf8(version.stdout).unwrap().trim_end(),
        "review-ready 1.3.0"
    );

    exits(
        &dir,
        0,
        "gate --profile bas --pack @/bas-ready --output pack",
    );
    let pack = std::fs::read_to_string(dir.join("pack/readiness-pack.json")).unwrap();
    let expected = std::env::var("ACCOUNTING_REVIEW_SOURCE_COMMIT")
        .unwrap_or_else(|_| SOURCE_COMMIT.to_owned());
    assert_eq!(value_after(&pack, "\"producer\"", "commit"), expected);
    exits(
        &dir,
        2,
        "gate --profile bas --pack @/bas-not-ready --output pack-nr",
    );
    exits(
        &dir,
        2,
        "gate --profile bas --pack @/bas-blocked --output pack-bl",
    );
    let blocked = std::fs::read_to_string(dir.join("pack-bl/readiness-pack.json")).unwrap();
    assert_eq!(value_after(&blocked, "{", "overall_status"), "BLOCKED");
    views_and_intake(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
}

fn views_and_intake(dir: &Path) {
    exits(dir, 0, "view --pack-dir pack");
    exits(dir, 0, "view --pack-dir pack-bl");
    exits(
        dir,
        0,
        "compare --previous-pack-dir pack --current-pack-dir pack",
    );
    exits(
        dir,
        0,
        "gate --profile month_end --pack @/month-end-ready --output month-pack",
    );
    exits(
        dir,
        0,
        "gate --profile year_end --pack @/year-end-ready --output year-pack",
    );
    let intake = review_ready(
        dir,
        "intake --synthetic --source @/document-intake/invoice.txt --text @/document-intake/invoice.txt \
         --text-origin manual --period-end 2026-03-31 --output document --entity",
        &["Cedar and Pine Consulting Pty Ltd"],
    );
    assert!(intake.status.success(), "{intake:?}");
    exits(dir, 0, "view-document --bundle document");
}
