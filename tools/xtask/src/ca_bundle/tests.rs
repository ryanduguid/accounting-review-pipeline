// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Offline cases on every pull request: a reworded NOTICE or a bundle refresh
//! that misses NOTICE fails here before the weekly PyPI run.

use super::*;
use serde_json::json;
use std::cell::RefCell;
use std::path::PathBuf;

fn package() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/xero-trial-balance-export")
}

fn notice() -> String {
    std::fs::read_to_string(package().join("NOTICE")).expect("NOTICE")
}

fn bundle() -> Vec<u8> {
    std::fs::read(package().join("data/cacert.pem")).expect("bundle")
}

fn version() -> String {
    recorded(&notice()).expect("record").0
}

fn le16(out: &mut Vec<u8>, value: usize) {
    out.extend_from_slice(&u16::try_from(value).expect("u16").to_le_bytes());
}

fn le32(out: &mut Vec<u8>, value: usize) {
    out.extend_from_slice(&u32::try_from(value).expect("u32").to_le_bytes());
}

/// A zip archive of (name, method, stored bytes, original length) members.
fn zip(members: &[(&str, usize, Vec<u8>, usize)]) -> Vec<u8> {
    let (mut out, mut central) = (Vec::new(), Vec::new());
    for (name, method, data, length) in members {
        let offset = out.len();
        out.extend_from_slice(b"PK\x03\x04\x14\0\0\0");
        le16(&mut out, *method);
        out.extend_from_slice(&[0; 8]);
        for value in [data.len(), *length] {
            le32(&mut out, value);
        }
        le16(&mut out, name.len());
        le16(&mut out, 0);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        central.extend_from_slice(b"PK\x01\x02\x14\0\x14\0\0\0");
        le16(&mut central, *method);
        central.extend_from_slice(&[0; 8]);
        for value in [data.len(), *length] {
            le32(&mut central, value);
        }
        le16(&mut central, name.len());
        central.extend_from_slice(&[0; 12]);
        le32(&mut central, offset);
        central.extend_from_slice(name.as_bytes());
    }
    let start = out.len();
    out.extend_from_slice(&central);
    out.extend_from_slice(b"PK\x05\x06\0\0\0\0");
    for _ in 0..2 {
        le16(&mut out, members.len());
    }
    le32(&mut out, central.len());
    le32(&mut out, start);
    le16(&mut out, 0);
    out
}

fn wheel(content: &[u8]) -> Vec<u8> {
    let deflated = miniz_oxide::deflate::compress_to_vec(content, 6);
    zip(&[
        ("certifi/__init__.py", 0, b"x".to_vec(), 1),
        (ENTRY, 8, deflated, content.len()),
    ])
}

fn release(wheel: &[u8]) -> Value {
    json!({"info": {"version": "fixture-version"}, "urls": [
        {"packagetype": "sdist", "url": "https://fixture.example/certifi.tar.gz"},
        {"packagetype": "bdist_wheel", "url": "https://fixture.example/wheel.whl",
         "digests": {"sha256": hex(&Sha256::digest(wheel))}},
    ]})
}

/// A fetch that answers PyPI with `release` and any other URL with `wheel`, logging each URL.
fn serve(release: Value, wheel: Vec<u8>, log: &RefCell<Vec<String>>) -> impl Fn(&str) -> Result<Vec<u8>, String> + '_ {
    move |url| {
        log.borrow_mut().push(url.to_owned());
        Ok(if url == PYPI {
            release.to_string().into_bytes()
        } else {
            wheel.clone()
        })
    }
}

#[test]
fn notice_records_the_embedded_bundle() {
    assert_eq!(check(&notice(), &bundle(), &version(), &bundle()), Ok(None));
}

#[test]
fn a_different_upstream_bundle_fails_with_the_refresh_step() {
    let problem = check(&notice(), &bundle(), "2099.1.1", b"different")
        .expect("check")
        .expect("problem");
    assert!(problem.contains(&format!(
        "certifi {}, but certifi 2099.1.1 ships a different bundle",
        version()
    )));
    assert!(problem.contains("'CA bundle refresh'"));
    let contributing = std::fs::read_to_string(package().join("CONTRIBUTING.md")).expect("CONTRIBUTING.md");
    assert!(contributing.replace("\r\n", "\n").contains("\n## CA bundle refresh\n"));
}

#[test]
fn a_bundle_notice_does_not_record_fails() {
    let mut changed = bundle();
    changed.push(b'\n');
    let problem = check(&notice(), &changed, &version(), &changed)
        .expect("check")
        .expect("problem");
    assert!(problem.contains("does not match the SHA-256 NOTICE records"));
}

#[test]
fn a_reworded_notice_is_an_error() {
    let digest = "a".repeat(64);
    let error = Err("NOTICE no longer records the certifi version and SHA-256; update this check".to_owned());
    for reworded in [
        notice().replace("CA bundle from certifi", "CA bundle from Certifi"),
        "CA bundle from certifi 1.0".to_owned(),
        format!("CA bundle from certifi  1.0 x Its SHA-256 is {digest}."),
        format!("CA bundle from certifi 1.0 x Its SHA-256 is{digest}."),
        format!("CA bundle from certifi 1.0 x Its SHA-256 is {digest}a."),
        format!("CA bundle from certifi 1.0 x Its SHA-256 is {}.", "A".repeat(64)),
    ] {
        assert_eq!(recorded(&reworded), error, "{reworded}");
    }
    // As in the regular expression, a failed candidate gives way to a later one.
    let text = format!(
        "CA bundle from certifi 1.0\nIts SHA-256 is x. Its SHA-256 is\n{digest}. CA bundle from certifi 2.0 Its SHA-256 is {}.",
        "b".repeat(64)
    );
    assert_eq!(recorded(&text), Ok(("1.0".to_owned(), digest)));
}

#[test]
fn curl_runs_without_curlrc_or_globbing_over_https_only() {
    assert_eq!(
        curl_args("https://fixture.example/[1]"),
        [
            "--disable",
            "--globoff",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-time",
            "60",
            "--",
            "https://fixture.example/[1]",
        ]
    );
}

#[test]
fn fetch_requires_https() {
    assert_eq!(
        fetch("http://fixture.example/wheel.whl"),
        Err("refusing a URL that is not HTTPS: http://fixture.example/wheel.whl".to_owned())
    );
    let missing = fetch_with("xtask-no-such-curl", "https://fixture.example/").expect_err("missing");
    assert!(missing.starts_with("xtask-no-such-curl: "), "{missing}");
    // Nothing listens on the discard port, so curl runs and fails.
    let error = fetch("https://127.0.0.1:9/").expect_err("refused");
    assert!(error.starts_with("https://127.0.0.1:9/: curl:"), "{error}");
}

#[test]
fn current_release_checks_the_wheel_digest_before_reading_its_bundle() {
    let wheel = wheel(b"synthetic certificate bundle");
    let log = RefCell::new(Vec::new());
    let result = current_release(&serve(release(&wheel), wheel.clone(), &log));
    assert_eq!(
        result,
        Ok(("fixture-version".to_owned(), b"synthetic certificate bundle".to_vec()))
    );
    assert_eq!(*log.borrow(), [PYPI, "https://fixture.example/wheel.whl"]);
    let mut wrong = release(&wheel);
    wrong["urls"][1]["digests"]["sha256"] = json!("0".repeat(64));
    let error = current_release(&serve(wrong, wheel, &log)).expect_err("digest");
    assert_eq!(
        error,
        "the certifi fixture-version wheel does not match the SHA-256 PyPI lists"
    );
}

#[test]
fn missing_or_ambiguous_wheels_fail_before_any_download() {
    for count in [0, 2] {
        let mut listing = release(&wheel(b"x"));
        let wheel_entry = listing["urls"][1].clone();
        listing["urls"] = json!(vec![wheel_entry; count]);
        let log = RefCell::new(Vec::new());
        let error = current_release(&serve(listing, Vec::new(), &log)).expect_err("count");
        assert_eq!(
            error,
            format!("expected one wheel for certifi fixture-version on PyPI, found {count}")
        );
        assert_eq!(*log.borrow(), [PYPI]);
    }
}

#[test]
fn malformed_pypi_answers_are_errors() {
    let answer = |text: &'static str| move |_: &str| Ok::<_, String>(text.as_bytes().to_vec());
    assert!(
        current_release(&answer("not json"))
            .expect_err("json")
            .starts_with("PyPI: ")
    );
    for (text, expected) in [
        ("{}", "PyPI omits 'info'"),
        (r#"{"info": {"version": 1}}"#, "PyPI's version is not a string"),
        (r#"{"info": {"version": "1"}, "urls": {}}"#, "PyPI's urls is not a list"),
        (
            r#"{"info": {"version": "1"}, "urls": [{}]}"#,
            "PyPI omits 'packagetype'",
        ),
        (
            r#"{"info": {"version": "1"}, "urls": [{"packagetype": "bdist_wheel", "url": 1}]}"#,
            "PyPI omits 'digests'",
        ),
        (
            r#"{"info": {"version": "1"}, "urls": [{"packagetype": "bdist_wheel", "url": 1, "digests": {"sha256": ""}}]}"#,
            "PyPI's wheel url is not a string",
        ),
    ] {
        assert_eq!(current_release(&answer(text)), Err(expected.to_owned()), "{text}");
    }
    let failing = |_: &str| Err::<Vec<u8>, String>("offline".to_owned());
    assert_eq!(current_release(&failing), Err("offline".to_owned()));
}

#[test]
fn zip_members_are_read_stored_or_deflated_and_anything_else_fails() {
    let archive = wheel(b"deflated bundle");
    assert_eq!(zip_member(&archive, ENTRY), Ok(b"deflated bundle".to_vec()));
    assert_eq!(zip_member(&archive, "certifi/__init__.py"), Ok(b"x".to_vec()));
    assert_eq!(
        zip_member(&archive, "missing"),
        Err("There is no item named 'missing' in the archive".to_owned())
    );
    let bzip = zip(&[(ENTRY, 12, b"x".to_vec(), 1)]);
    assert_eq!(
        zip_member(&bzip, ENTRY),
        Err(format!("{ENTRY} uses zip compression method 12"))
    );
    let unreadable = Err("the certifi wheel is not a readable zip archive".to_owned());
    let corrupt_deflate = zip(&[(ENTRY, 8, vec![0xff; 4], 4)]);
    let mut wrong_signature = archive.clone();
    let central = wrong_signature
        .windows(4)
        .position(|w| w == b"PK\x01\x02")
        .expect("central");
    wrong_signature[central] = b'X';
    let mut truncated = archive.clone();
    truncated.drain(..40);
    for broken in [b"not a zip".to_vec(), corrupt_deflate, wrong_signature, truncated] {
        assert_eq!(zip_member(&broken, ENTRY), unreadable);
    }
}

#[test]
fn a_package_reports_a_match_and_refuses_a_changed_bundle() {
    // A disposable per-process test fixture.
    // nosemgrep: rust.lang.security.temp-dir.temp-dir
    let directory = std::env::temp_dir().join(format!("xtask-ca-bundle-{}", std::process::id()));
    std::fs::create_dir_all(directory.join("data")).expect("package");
    std::fs::write(directory.join("NOTICE"), notice()).expect("NOTICE");
    std::fs::write(directory.join("data/cacert.pem"), bundle()).expect("bundle");
    let args = [directory.display().to_string()];
    let log = RefCell::new(Vec::new());
    let current = wheel(&bundle());
    let mut listing = release(&current);
    listing["info"]["version"] = json!(version());
    let result = check_package(&args, &serve(listing.clone(), current, &log));
    assert_eq!(
        result,
        Ok(format!(
            "data/cacert.pem matches the current certifi release, {}.\n",
            version()
        ))
    );
    let changed = wheel(b"different");
    listing["urls"][1]["digests"]["sha256"] = json!(hex(&Sha256::digest(&changed)));
    let error = check_package(&args, &serve(listing, changed, &log)).expect_err("changed");
    assert!(error.contains("ships a different bundle"), "{error}");
    std::fs::write(directory.join("NOTICE"), [0xff]).expect("NOTICE");
    assert_eq!(
        check_package(&args, &serve(json!({}), Vec::new(), &log)),
        Err("NOTICE is not UTF-8".to_owned())
    );
    std::fs::remove_dir_all(&directory).expect("clean up");
    let error = check_package(&args, &serve(json!({}), Vec::new(), &log)).expect_err("missing");
    assert!(error.contains("NOTICE"), "{error}");
    let two = ["first".to_owned(), "second".to_owned()];
    assert_eq!(
        check_package(&two, &serve(json!({}), Vec::new(), &log)),
        Err("expected at most one PACKAGE_DIR".to_owned())
    );
}
