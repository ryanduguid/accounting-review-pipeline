// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Release-binary smoke. CI runs it with `cargo test --release --test
//! release_smoke` on the default features, from an empty directory, so it
//! proves the binary carries its bundled data and the documented exit codes hold.

use std::process::Command;

#[test]
fn bundled_demo_runs_from_an_empty_directory() {
    let dir = std::env::temp_dir().join(format!("eaa-release-smoke-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let binary = env!("CARGO_BIN_EXE_elizabeth-anne-alexander");
    let evaluate = Command::new(binary)
        .args([
            "evaluate",
            "--context",
            "samples/contexts/sample-monthly-variance.context.json",
        ])
        .args(["--request", "samples/requests/sample-revenue-variance.request.json"])
        .args(["--policy", "policy/demo-policy-v1.json", "--out", "build/demo"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(evaluate.status.success(), "{evaluate:?}");
    let validate = Command::new(binary)
        .args(["validate-review", "--evidence", "build/demo/reviewer-evidence.json"])
        .args(["--receipt", "build/demo/receipt.json"])
        .args(["--decision", "samples/decisions/sample-review-decision.json"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(validate.status.success(), "{validate:?}");
    assert!(dir.join("build/demo/receipt.json").is_file());
    std::fs::remove_dir_all(&dir).unwrap();
}
