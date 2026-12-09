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
}

#[test]
fn cli_signoff_rejects_expected_head_hash_on_record() {
    let dir = TempDir::new();
    let j = dir.0.join("signoff.jsonl");
    let art = dir.0.join("bas.json");
    fs::write(
        &art,
        r#"{"status":"PASS","ready_for_lodgment":true,"findings":[]}"#,
    )
    .unwrap();
    let bad_rec = run_cli(&[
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
        "draft",
        "--practitioner",
        "prac_01",
        "--timestamp",
        "2026-10-15T10:00:00Z",
        "--event-id",
        "ev-bad",
        "--expected-head-hash",
        &"0".repeat(64),
    ]);
    assert_eq!(bad_rec.status.code(), Some(1), "{bad_rec:?}");
    assert!(
        String::from_utf8(bad_rec.stderr)
            .unwrap()
            .contains("--expected-head-hash is only supported with --action verify")
    );
}

#[test]
fn cli_signoff_detects_real_complete_event_tail_rollback() {
    let dir = TempDir::new();
    let j = dir.0.join("signoff.jsonl");
    let art = dir.0.join("bas.json");
    fs::write(
        &art,
        r#"{"status":"PASS","ready_for_lodgment":true,"findings":[]}"#,
    )
    .unwrap();

    for (ev, st) in [("e1", "draft"), ("e2", "reviewed"), ("e3", "approved")] {
        assert_eq!(record_cli(&j, &art, ev, st).status.code(), Some(0));
    }
    let withdrawn = record_cli(&j, &art, "e4", "withdrawn");
    assert_eq!(withdrawn.status.code(), Some(0), "{withdrawn:?}");
    let out_str = String::from_utf8(withdrawn.stdout).unwrap();
    let saved_head = out_str
        .lines()
        .find(|l| l.contains("\"head_hash\""))
        .unwrap()
        .split('"')
        .nth(3)
        .unwrap();

    // Truncate the last complete line ('withdrawn') to simulate tail rollback resurrecting 'approved'
    let full = fs::read_to_string(&j).unwrap();
    let rolled_back: String = full.lines().take(3).collect::<Vec<_>>().join("\n") + "\n";
    fs::write(&j, rolled_back).unwrap();

    let res = run_cli(&[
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
        saved_head,
    ]);
    assert_eq!(res.status.code(), Some(1), "{res:?}");
    assert!(
        String::from_utf8(res.stderr)
            .unwrap()
            .contains("expected-head-hash")
    );
}

#[cfg(unix)]
#[test]
fn cli_signoff_enforces_exact_0600_under_restrictive_umask() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new();
    let j = dir.0.join("signoff.jsonl");
    let lock = dir.0.join("signoff.jsonl.lock");
    let art = dir.0.join("bas.json");
    fs::write(
        &art,
        r#"{"status":"PASS","ready_for_lodgment":true,"findings":[]}"#,
    )
    .unwrap();
    let script = concat!(
        r#"umask 0277 && "#,
        r#""$1" signoff --action record --journal "$2" --artifact "$3" --artifact-id bas-q3 --status draft --practitioner prac_01 --timestamp 2026-10-15T10:00:00Z --event-id ev-umask-1 && "#,
        r#"exec "$1" signoff --action record --journal "$2" --artifact "$3" --artifact-id bas-q3 --status reviewed --practitioner prac_01 --timestamp 2026-10-15T10:01:00Z --event-id ev-umask-2"#,
    );
    let out = Command::new("sh")
        .arg("-c")
        .arg(script)
        .arg("sh")
        .arg(env!("CARGO_BIN_EXE_close-control"))
        .arg(&j)
        .arg(&art)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        fs::metadata(&j).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        fs::metadata(&lock).unwrap().permissions().mode() & 0o777,
        0o600
    );
}
