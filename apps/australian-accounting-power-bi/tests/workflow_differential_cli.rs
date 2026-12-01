// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! The differential tool refuses what it cannot run, with a failing status.

#![cfg(feature = "probe")]

use std::process::Command;

#[test]
fn an_unknown_option_prints_the_usage_and_fails() {
    let output = Command::new(env!("CARGO_BIN_EXE_workflow-differential"))
        .arg("--unknown")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr).trim_end(),
        "Use --python PATH --oracle APP --bin-dir PATH [--seed INTEGER]."
    );
}

#[test]
fn a_seed_that_is_not_an_integer_or_a_missing_path_is_refused() {
    for (args, expected) in [
        (["--seed", "x"], "invalid digit found in string"),
        (["--seed", "1"], "Missing --python."),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_workflow-differential"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(String::from_utf8_lossy(&output.stderr).trim_end(), expected);
    }
}
