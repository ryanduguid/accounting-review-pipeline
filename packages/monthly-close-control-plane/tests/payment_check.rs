// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! CLI integration tests for `close-control payment-check`.

#[path = "support/temp.rs"]
mod temp;

use monthly_close_control_plane::{
    payment_check::{
        CODE_CALLBACK_VERIFIED, CODE_HOLD_BANK_DETAIL_CHANGE, compute_destination_tuple_sha256,
        compute_file_sha256,
    },
    pyjson::{self, Json},
    sha256,
};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use temp::TempDir;

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_close-control"))
        .args(args)
        .output()
        .unwrap()
}

fn syn_bsb(p1: &str, p2: &str) -> String {
    format!("{p1}-{p2}")
}

fn syn_acct(p1: &str, p2: &str) -> String {
    format!("{p1}{p2}")
}

fn make_aba(rows: &[(&str, &str, &str, u64, &str, &str)], t_bsb: &str, t_acct: &str) -> String {
    let header = format!(
        "0{:17}01NAB{:7}{:<26}309001{:<12}091226{:40}",
        "", "", "VARROCK VENTURES PTY LTD", "SUPPLIERS", ""
    );
    let mut lines = vec![header];
    let mut cr = 0u64;
    let mut dr = 0u64;
    for &(bsb, acct, code, cents, title, lodg) in rows {
        if code == "13" {
            dr += cents;
        } else {
            cr += cents;
        }
        lines.push(format!(
            "1{bsb}{acct:>9} {code}{cents:010}{title:<32}{lodg:<18}{t_bsb}{t_acct:>9}{:<16}00000000",
            "VARROCK VENTURES"
        ));
    }
    let net = cr.abs_diff(dr);
    lines.push(format!(
        "7999-999{:12}{net:010}{cr:010}{dr:010}{:24}{:06}{:40}",
        "",
        "",
        rows.len(),
        ""
    ));
    lines.join("\n") + "\n"
}

fn write_baseline_refs(path: &Path, entries: &[(&str, &str, &str, Option<&str>)]) {
    let arr: Vec<Json> = entries
        .iter()
        .map(|(title, b, a, sref)| {
            let mut obj = Json::object([
                ("account_title", Json::str(title)),
                ("bsb", Json::str(b)),
                ("account_number", Json::str(a)),
            ]);
            if let Some(r) = sref {
                obj.set("supplier_ref", Json::str(r));
            }
            obj
        })
        .collect();
    fs::write(
        path,
        pyjson::dumps(
            &Json::object([
                ("schema_version", Json::int(1)),
                ("digest_key", Json::str(&digest_key())),
                ("suppliers", Json::Array(arr)),
            ]),
            true,
        ),
    )
    .unwrap();
}

fn write_baseline(path: &Path, entries: &[(&str, &str, &str)]) {
    let refs: Vec<_> = entries.iter().map(|&(t, b, a)| (t, b, a, None)).collect();
    write_baseline_refs(path, &refs);
}

fn assert_clean_outputs(out: &Output, files: &[&Path], secrets: &[&str]) {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    for s in secrets {
        assert!(!stdout.contains(s), "raw secret leaked to stdout");
        assert!(!stderr.contains(s), "raw secret leaked to stderr");
        for f in files {
            let text = fs::read_to_string(f).unwrap();
            assert!(!text.contains(s), "raw secret leaked to {}", f.display());
        }
    }
}

#[test]
fn cli_payment_check_help_lists_options() {
    let help = run_cli(&["payment-check", "--help"]);
    assert_eq!(help.status.code(), Some(0));
    let txt = String::from_utf8(help.stdout).unwrap();
    for flag in [
        "--aba",
        "--baseline",
        "--callbacks",
        "--as-of",
        "--verify-artifact",
    ] {
        assert!(txt.contains(flag), "missing {flag}");
    }
}

fn write_clean_batch(path: &Path) -> [String; 4] {
    let (b1, a1) = (syn_bsb("062", "000"), syn_acct("112", "233445"));
    let (tb, ta) = (syn_bsb("082", "001"), syn_acct("998", "877665"));
    fs::write(
        path,
        make_aba(
            &[(
                &b1,
                &a1,
                "50",
                240_000,
                "LUMBRIDGE CIVIL PTY LTD",
                "INV-801",
            )],
            &tb,
            &ta,
        ),
    )
    .unwrap();
    [b1, a1, tb, ta]
}

#[test]
fn cli_payment_check_clean_pass() {
    let dir = TempDir::new();
    let (aba_p, base_p, out_j, out_m) = (
        dir.join("batch.aba"),
        dir.join("baseline.json"),
        dir.join("report.json"),
        dir.join("report.md"),
    );
    let [b1, a1, tb, ta] = write_clean_batch(&aba_p);
    write_baseline_refs(
        &base_p,
        &[("Lumbridge Civil Pty Ltd", &b1, &a1, Some("INV-801"))],
    );
    let res = run_cli(&[
        "payment-check",
        "--aba",
        aba_p.to_str().unwrap(),
        "--baseline",
        base_p.to_str().unwrap(),
        "--as-of",
        "2026-12-09T12:00:00Z",
        "--out-json",
        out_j.to_str().unwrap(),
        "--out-md",
        out_m.to_str().unwrap(),
    ]);
    assert_eq!(res.status.code(), Some(0), "{res:?}");
    assert!(String::from_utf8_lossy(&res.stdout).contains("\"status\": \"PASS\""));
    assert_clean_outputs(
        &res,
        &[&out_j, &out_m],
        &[&b1, &a1, &tb, &ta, &b1.replace('-', "")],
    );
}

#[test]
fn cli_payment_check_title_only_forces_review() {
    let dir = TempDir::new();
    let (aba_p, base_p, out_j) = (
        dir.join("batch.aba"),
        dir.join("baseline.json"),
        dir.join("report.json"),
    );
    let [b1, a1, _, _] = write_clean_batch(&aba_p);
    write_baseline(&base_p, &[("Lumbridge Civil Pty Ltd", &b1, &a1)]);
    let title_only = run_payment_cli(&aba_p, &base_p, None, &out_j);
    assert_eq!(title_only.status.code(), Some(2), "{title_only:?}");
    assert!(String::from_utf8_lossy(&title_only.stdout).contains("MUTABLE_ACCOUNT_TITLE_WARNING"));
}

fn digest_key() -> String {
    "ab".repeat(32)
}

fn signoff_record(journal: &Path, art: &Path, ev: &str, status: &str) -> Output {
    run_cli(&[
        "signoff",
        "--action",
        "record",
        "--journal",
        journal.to_str().unwrap(),
        "--artifact",
        art.to_str().unwrap(),
        "--artifact-id",
        "pay-1",
        "--status",
        status,
        "--practitioner",
        "prac_01",
        "--timestamp",
        "2026-12-09T10:00:00Z",
        "--event-id",
        ev,
    ])
}

fn write_callback(path: &Path, key: &str, tuple_sha: &str, batch_sha: &str, baseline_sha: &str) {
    let entry = Json::object([
        ("callback_id", Json::str("cb-falador-1")),
        ("payee_key", Json::str(key)),
        ("destination_tuple_sha256", Json::str(tuple_sha)),
        ("batch_sha256", Json::str(batch_sha)),
        ("baseline_sha256", Json::str(baseline_sha)),
        ("practitioner", Json::str("prac_01")),
        ("timestamp", Json::str("2026-12-09T10:05:00Z")),
        ("expires_at", Json::str("2026-12-10T10:05:00Z")),
        ("revoked", Json::Bool(false)),
    ]);
    let doc = Json::object([
        ("schema_version", Json::int(1)),
        ("confirmations", Json::Array(vec![entry])),
    ]);
    fs::write(path, pyjson::dumps(&doc, true)).unwrap();
}

fn run_payment_cli(aba: &Path, base: &Path, cb: Option<&Path>, out_json: &Path) -> Output {
    let mut args = vec![
        "payment-check",
        "--aba",
        aba.to_str().unwrap(),
        "--baseline",
        base.to_str().unwrap(),
        "--as-of",
        "2026-12-09T12:00:00Z",
        "--out-json",
        out_json.to_str().unwrap(),
    ];
    if let Some(p) = cb {
        args.extend(["--callbacks", p.to_str().unwrap()]);
    }
    run_cli(&args)
}

fn verify_artifact_cli(aba: &Path, base: &Path, artifact: &Path) -> Output {
    run_cli(&[
        "payment-check",
        "--aba",
        aba.to_str().unwrap(),
        "--baseline",
        base.to_str().unwrap(),
        "--verify-artifact",
        artifact.to_str().unwrap(),
    ])
}

fn setup_changed_fixture(
    dir: &TempDir,
) -> (
    std::path::PathBuf,
    std::path::PathBuf,
    std::path::PathBuf,
    String,
    [String; 5],
) {
    let (old_b, new_b, a1) = (
        syn_bsb("062", "000"),
        syn_bsb("063", "010"),
        syn_acct("334", "455667"),
    );
    let (tb, ta) = (syn_bsb("082", "001"), syn_acct("998", "877665"));
    let aba_bytes = make_aba(
        &[(
            &new_b,
            &a1,
            "50",
            95_000,
            "FALADOR FREIGHT PTY LTD",
            "INV-902",
        )],
        &tb,
        &ta,
    );
    let (aba_path, base_path, out_json) = (
        dir.join("batch.aba"),
        dir.join("base.json"),
        dir.join("pay.json"),
    );
    fs::write(&aba_path, &aba_bytes).unwrap();
    write_baseline(&base_path, &[("Falador Freight Pty Ltd", &old_b, &a1)]);
    (
        aba_path,
        base_path,
        out_json,
        aba_bytes,
        [old_b, new_b, a1, tb, ta],
    )
}

#[test]
fn cli_payment_check_hold_blocks_signoff_until_callback_verified() {
    let dir = TempDir::new();
    let (aba_path, base_path, out_json, _, secrets) = setup_changed_fixture(&dir);
    let hold = run_payment_cli(&aba_path, &base_path, None, &out_json);
    assert_eq!(hold.status.code(), Some(2), "{hold:?}");
    assert!(
        fs::read_to_string(&out_json)
            .unwrap()
            .contains(CODE_HOLD_BANK_DETAIL_CHANGE)
    );
    let refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
    assert_clean_outputs(&hold, &[&out_json], &refs);
    let journal = dir.join("signoff.jsonl");
    assert_eq!(
        signoff_record(&journal, &out_json, "ev-1", "draft")
            .status
            .code(),
        Some(0)
    );
    assert_eq!(
        signoff_record(&journal, &out_json, "ev-2", "reviewed")
            .status
            .code(),
        Some(0)
    );
    let blocked = signoff_record(&journal, &out_json, "ev-3", "approved");
    assert_eq!(blocked.status.code(), Some(1), "{blocked:?}");
    assert!(String::from_utf8_lossy(&blocked.stderr).contains(CODE_HOLD_BANK_DETAIL_CHANGE));
}

#[test]
fn cli_payment_check_callback_verified_allows_signoff() {
    let dir = TempDir::new();
    let (aba_path, base_path, out_json, aba_bytes, secrets) = setup_changed_fixture(&dir);
    let cb_path = dir.join("cb.json");
    let tuple_sha = compute_destination_tuple_sha256(
        &digest_key(),
        "falador freight pty ltd",
        &secrets[1],
        &secrets[2],
        "FALADOR FREIGHT PTY LTD",
    );
    let base_bytes = fs::read(&base_path).unwrap();
    write_callback(
        &cb_path,
        "falador freight pty ltd",
        &tuple_sha,
        &compute_file_sha256(&digest_key(), &aba_bytes),
        &sha256(&base_bytes),
    );
    let verified = run_payment_cli(&aba_path, &base_path, Some(&cb_path), &out_json);
    assert_eq!(verified.status.code(), Some(2), "{verified:?}");
    let v_doc = fs::read_to_string(&out_json).unwrap();
    assert!(v_doc.contains(CODE_CALLBACK_VERIFIED));
    assert!(v_doc.contains("structured practitioner attestation only"));
    assert!(v_doc.contains("callback_id uniqueness is file-local"));
    assert!(!v_doc.contains(CODE_HOLD_BANK_DETAIL_CHANGE));
    let refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
    assert_clean_outputs(&verified, &[&out_json], &refs);
    let journal = dir.join("signoff.jsonl");
    for (ev, st) in [
        ("ev-1", "draft"),
        ("ev-2", "reviewed"),
        ("ev-3", "approved"),
    ] {
        assert_eq!(
            signoff_record(&journal, &out_json, ev, st).status.code(),
            Some(0)
        );
    }
}

#[test]
fn cli_payment_check_rejects_malformed_inputs_without_leaks() {
    let dir = TempDir::new();
    let (b1, a1) = (syn_bsb("062", "000"), syn_acct("112", "233445"));
    let (tb, ta) = (syn_bsb("082", "001"), syn_acct("998", "877665"));
    let aba_path = dir.join("bad.aba");
    let base_path = dir.join("baseline.json");
    write_baseline(&base_path, &[("Lumbridge Civil Pty Ltd", &b1, &a1)]);
    // Wrong transaction code '99' inside ABA detail record.
    let bad_aba = make_aba(
        &[(&b1, &a1, "99", 50_000, "LUMBRIDGE CIVIL PTY LTD", "INV-1")],
        &tb,
        &ta,
    );
    fs::write(&aba_path, bad_aba).unwrap();
    let err = run_cli(&[
        "payment-check",
        "--aba",
        aba_path.to_str().unwrap(),
        "--baseline",
        base_path.to_str().unwrap(),
    ]);
    assert_eq!(err.status.code(), Some(1));
    assert_clean_outputs(&err, &[], &[&b1, &a1, &tb, &ta]);

    let missing = run_cli(&[
        "payment-check",
        "--aba",
        dir.join("missing.aba").to_str().unwrap(),
        "--baseline",
        base_path.to_str().unwrap(),
    ]);
    assert_eq!(missing.status.code(), Some(1));

    let missing_flag = run_cli(&["payment-check"]);
    assert_eq!(missing_flag.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&missing_flag.stderr)
            .contains("usage: close-control payment-check")
    );
}

fn signoff_verify(journal: &Path, art: &Path) -> Output {
    run_cli(&[
        "signoff",
        "--action",
        "verify",
        "--journal",
        journal.to_str().unwrap(),
        "--artifact",
        art.to_str().unwrap(),
        "--artifact-id",
        "pay-1",
    ])
}

#[test]
fn cli_signoff_rejects_stale_payment_check_after_aba_mutation() {
    let dir = TempDir::new();
    let (b1, a1) = (syn_bsb("062", "000"), syn_acct("112", "233445"));
    let (tb, ta) = (syn_bsb("082", "001"), syn_acct("998", "877665"));
    let (aba_p, base_p, out_j, jnl) = (
        dir.join("batch.aba"),
        dir.join("base.json"),
        dir.join("pay.json"),
        dir.join("signoff.jsonl"),
    );
    write_baseline_refs(
        &base_p,
        &[("Lumbridge Civil Pty Ltd", &b1, &a1, Some("INV-801"))],
    );
    let mk = |c| {
        make_aba(
            &[(&b1, &a1, "50", c, "LUMBRIDGE CIVIL PTY LTD", "INV-801")],
            &tb,
            &ta,
        )
    };
    fs::write(&aba_p, mk(240_000)).unwrap();
    assert_eq!(
        run_payment_cli(&aba_p, &base_p, None, &out_j).status.code(),
        Some(0)
    );
    for (ev, st) in [("e1", "draft"), ("e2", "reviewed"), ("e3", "approved")] {
        assert_eq!(signoff_record(&jnl, &out_j, ev, st).status.code(), Some(0));
    }
    assert_eq!(signoff_verify(&jnl, &out_j).status.code(), Some(0));
    assert_eq!(
        verify_artifact_cli(&aba_p, &base_p, &out_j).status.code(),
        Some(0)
    );
    let unchanged = fs::read(&out_j).unwrap();
    fs::write(&aba_p, mk(240_001)).unwrap();
    assert_eq!(fs::read(&out_j).unwrap(), unchanged);
    let stale_src = verify_artifact_cli(&aba_p, &base_p, &out_j);
    assert_eq!(stale_src.status.code(), Some(2), "{stale_src:?}");
    let txt = String::from_utf8_lossy(&stale_src.stdout);
    assert!(txt.contains("\"stale\": true") && txt.contains("\"aba_sha_matches\": false"));
    fs::write(
        &out_j,
        String::from_utf8(unchanged)
            .unwrap()
            .replacen("240000", "240001", 1),
    )
    .unwrap();
    let stale_signoff = signoff_verify(&jnl, &out_j);
    assert_eq!(stale_signoff.status.code(), Some(2), "{stale_signoff:?}");
    assert!(String::from_utf8_lossy(&stale_signoff.stdout).contains("\"stale\": true"));
}

#[test]
fn cli_payment_check_as_of_rejects_expired_and_future_callbacks() {
    let dir = TempDir::new();
    let (aba_path, base_path, out_json, aba_bytes, secrets) = setup_changed_fixture(&dir);
    let cb_path = dir.join("cb.json");
    let tuple_sha = compute_destination_tuple_sha256(
        &digest_key(),
        "falador freight pty ltd",
        &secrets[1],
        &secrets[2],
        "FALADOR FREIGHT PTY LTD",
    );
    let base_bytes = fs::read(&base_path).unwrap();
    write_callback(
        &cb_path,
        "falador freight pty ltd",
        &tuple_sha,
        &compute_file_sha256(&digest_key(), &aba_bytes),
        &sha256(&base_bytes),
    );
    for (as_of, exp_cb_status) in [
        ("2026-12-11T00:00:00Z", "expired_callback"),
        ("2026-12-09T09:00:00Z", "future_callback"),
    ] {
        let out = run_cli(&[
            "payment-check",
            "--aba",
            aba_path.to_str().unwrap(),
            "--baseline",
            base_path.to_str().unwrap(),
            "--callbacks",
            cb_path.to_str().unwrap(),
            "--as-of",
            as_of,
            "--out-json",
            out_json.to_str().unwrap(),
        ]);
        assert_eq!(out.status.code(), Some(2), "{as_of}: {out:?}");
        let doc = fs::read_to_string(&out_json).unwrap();
        assert!(
            doc.contains(CODE_HOLD_BANK_DETAIL_CHANGE) && doc.contains(exp_cb_status),
            "{doc}"
        );
    }
}

fn verify_artifact_cb_cli(aba: &Path, base: &Path, art: &Path, cb: &Path, as_of: &str) -> Output {
    run_cli(&[
        "payment-check",
        "--aba",
        aba.to_str().unwrap(),
        "--baseline",
        base.to_str().unwrap(),
        "--callbacks",
        cb.to_str().unwrap(),
        "--as-of",
        as_of,
        "--verify-artifact",
        art.to_str().unwrap(),
    ])
}

#[test]
fn cli_verify_artifact_preserves_blocked_status() {
    let dir = TempDir::new();
    let (aba_path, base_path, out_json, _, _) = setup_changed_fixture(&dir);
    let run = run_payment_cli(&aba_path, &base_path, None, &out_json);
    assert_eq!(run.status.code(), Some(2));
    let blk = verify_artifact_cli(&aba_path, &base_path, &out_json);
    assert_eq!(blk.status.code(), Some(2), "{blk:?}");
    let out = String::from_utf8_lossy(&blk.stdout);
    assert!(out.contains("\"status\": \"BLOCKED\"") && out.contains("\"verified\": false"));
    assert!(out.contains("\"artifact_integrity\": \"VALID\""));
    assert!(out.contains("\"payment_control_status\": \"BLOCKED\""));
}

fn setup_falador_cb(
    dir: &TempDir,
    base_path: &Path,
    aba_bytes: &str,
    secrets: &[String; 5],
) -> std::path::PathBuf {
    let cb_path = dir.join("cb.json");
    let tuple_sha = compute_destination_tuple_sha256(
        &digest_key(),
        "falador freight pty ltd",
        &secrets[1],
        &secrets[2],
        "FALADOR FREIGHT PTY LTD",
    );
    let base_sha = sha256(&fs::read(base_path).unwrap());
    write_callback(
        &cb_path,
        "falador freight pty ltd",
        &tuple_sha,
        &compute_file_sha256(&digest_key(), aba_bytes),
        &base_sha,
    );
    cb_path
}

#[test]
fn cli_verify_artifact_checks_callback_expiry_and_preserves_review() {
    let dir = TempDir::new();
    let (aba_path, base_path, out_json, aba_bytes, secrets) = setup_changed_fixture(&dir);
    let cb = setup_falador_cb(&dir, &base_path, &aba_bytes, &secrets);
    let rev = run_payment_cli(&aba_path, &base_path, Some(&cb), &out_json);
    assert_eq!(rev.status.code(), Some(2));
    let fresh = verify_artifact_cb_cli(
        &aba_path,
        &base_path,
        &out_json,
        &cb,
        "2026-12-09T12:00:00Z",
    );
    assert_eq!(fresh.status.code(), Some(2), "{fresh:?}");
    let fs_out = String::from_utf8_lossy(&fresh.stdout);
    assert!(
        fs_out.contains("\"status\": \"REVIEW\"") && fs_out.contains("\"callbacks_fresh\": true")
    );
    assert!(
        fs_out.contains("\"payment_control_status\": \"REVIEW\"")
            && fs_out.contains("\"verified\": false")
    );
    let exp = verify_artifact_cb_cli(
        &aba_path,
        &base_path,
        &out_json,
        &cb,
        "2026-12-11T00:00:00Z",
    );
    assert_eq!(exp.status.code(), Some(2), "{exp:?}");
    let exp_s = String::from_utf8_lossy(&exp.stdout);
    assert!(
        exp_s.contains("\"status\": \"BLOCKED\"")
            && exp_s.contains("\"stale\": true")
            && exp_s.contains("\"callbacks_fresh\": false")
    );
}

#[test]
fn cli_verify_artifact_rejects_redacted_as_of_with_exit_2() {
    let dir = TempDir::new();
    let (aba_path, base_path, out_json, _, _) = setup_changed_fixture(&dir);
    assert_eq!(
        run_payment_cli(&aba_path, &base_path, None, &out_json)
            .status
            .code(),
        Some(2)
    );
    let mut doc = pyjson::loads(&fs::read_to_string(&out_json).unwrap()).unwrap();
    doc.set("verification_as_of_utc", Json::str("2026-***T12:00:00Z"));
    fs::write(&out_json, pyjson::pretty(&doc)).unwrap();
    let ver = verify_artifact_cli(&aba_path, &base_path, &out_json);
    assert_eq!(ver.status.code(), Some(2), "{ver:?}");
    let out = String::from_utf8_lossy(&ver.stdout);
    assert!(
        out.contains("\"artifact_integrity\": \"INVALID\"")
            && out.contains("\"status\": \"BLOCKED\"")
    );
}
