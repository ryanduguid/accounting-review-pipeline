// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! CLI integration tests for `close-control signoff`.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "mccp-signoff-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_close-control"))
        .args(args)
        .output()
        .unwrap()
}

fn record_cli(j: &Path, art: &Path, ev: &str, st: &str) -> Output {
    run_cli(&[
        "signoff",
        "--action",
        "record",
        "--journal",
        j.to_str().unwrap(),
        "--artifact",
        art.to_str().unwrap(),
        "--artifact-id",
        "bas-q3",
        "--status",
        st,
        "--practitioner",
        "prac_01",
        "--timestamp",
        "2026-10-15T10:00:00Z",
        "--event-id",
        ev,
    ])
}

fn verify_cli(j: &Path, art: &Path) -> Output {
    run_cli(&[
        "signoff",
        "--action",
        "verify",
        "--journal",
        j.to_str().unwrap(),
        "--artifact",
        art.to_str().unwrap(),
        "--artifact-id",
        "bas-q3",
    ])
}

#[test]
fn cli_signoff_help_record_verify_and_stale_exit_codes() {
    let help = run_cli(&["signoff", "--help"]);
    assert_eq!(help.status.code(), Some(0));
    assert!(
        String::from_utf8(help.stdout)
            .unwrap()
            .contains("--supersedes")
    );

    let dir = TempDir::new();
    let j = dir.0.join("signoff.jsonl");
    let art = dir.0.join("bas.json");
    fs::write(
        &art,
        r#"{"status":"PASS","ready_for_lodgment":true,"findings":[]}"#,
    )
    .unwrap();

    for (ev, st) in [
        ("ev-1", "draft"),
        ("ev-2", "reviewed"),
        ("ev-3", "approved"),
    ] {
        let out = record_cli(&j, &art, ev, st);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
    }

    let ok = verify_cli(&j, &art);
    assert_eq!(ok.status.code(), Some(0), "{ok:?}");
    assert!(
        String::from_utf8(ok.stdout)
            .unwrap()
            .contains("\"approval_valid\": true")
    );

    fs::write(
        &art,
        r#"{"status":"PASS","ready_for_lodgment":true,"findings":[],"v":2}"#,
    )
    .unwrap();
    let stale = verify_cli(&j, &art);
    assert_eq!(stale.status.code(), Some(2), "{stale:?}");
    assert!(
        String::from_utf8(stale.stdout)
            .unwrap()
            .contains("\"stale\": true")
    );
}

#[test]
fn cli_signoff_blocks_hold_unreconciled_bank_and_invalid_action() {
    let dir = TempDir::new();
    let j = dir.0.join("signoff.jsonl");
    let art = dir.0.join("bas-hold.json");
    fs::write(
        &art,
        r#"{"status":"REVIEW","ready_for_lodgment":false,"bank_reconciliation":{"hold_active":true},"findings":[{"code":"HOLD_UNRECONCILED_BANK"}]}"#,
    )
    .unwrap();

    for (ev, st) in [("ev-1", "draft"), ("ev-2", "reviewed")] {
        assert_eq!(record_cli(&j, &art, ev, st).status.code(), Some(0));
    }

    let blocked = record_cli(&j, &art, "ev-3", "approved");
    assert_eq!(blocked.status.code(), Some(1), "{blocked:?}");
    assert!(
        String::from_utf8(blocked.stderr)
            .unwrap()
            .contains("HOLD_UNRECONCILED_BANK")
    );

    let bad_action = run_cli(&[
        "signoff",
        "--action",
        "bogus",
        "--journal",
        j.to_str().unwrap(),
        "--artifact",
        art.to_str().unwrap(),
        "--artifact-id",
        "bas-q3",
    ]);
    assert_eq!(bad_action.status.code(), Some(1), "{bad_action:?}");

    // --expected-head-hash mismatch detects complete-event rollback
    let rollback = run_cli(&[
        "signoff",
        "--action",
        "verify",
        "--journal",
        j.to_str().unwrap(),
        "--artifact",
        art.to_str().unwrap(),
        "--artifact-id",
        "bas-q3",
        "--expected-head-hash",
        &"0".repeat(64),
    ]);
    assert_eq!(rollback.status.code(), Some(1), "{rollback:?}");
    assert!(
        String::from_utf8(rollback.stderr)
            .unwrap()
            .contains("expected-head-hash")
    );
}
