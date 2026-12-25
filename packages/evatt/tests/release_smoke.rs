// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Release-binary smoke. CI runs it with `cargo test --release --test
//! release_smoke` on the default features, from an empty directory, with the
//! component's fabricated source samples.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const DISCLOSURE: &str = "--map entities.json --decision-ref sample-decision:42 --destination model:sample-";

/// Runs `evatt` in `dir` with `line`'s words and requires exit `code`.
fn exits(dir: &Path, code: i32, line: &str) -> Output {
    let binary = env!("CARGO_BIN_EXE_evatt");
    let output = Command::new(binary)
        .args(line.split_whitespace())
        .current_dir(dir)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(code), "{line}: {output:?}");
    output
}

fn git(dir: &Path, line: &str) -> String {
    let output = Command::new("git")
        .args(line.split_whitespace())
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {line}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn read(dir: &Path, name: &str) -> Vec<u8> {
    fs::read(dir.join(name)).unwrap()
}

#[test]
fn redaction_round_trip_runs_from_an_empty_directory() {
    let dir = std::env::temp_dir().join(format!("evatt-release-smoke-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // Every command asks git whether it would let you commit the map.
    git(&dir, "init --quiet .");
    fs::write(
        dir.join(".gitignore"),
        "entities.json\n*.triage.md\n*.disclosure.json\n",
    )
    .unwrap();
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("evatt/samples");
    for (sample, name) in [
        ("entities.sample.json", "entities.json"),
        ("entities-only.md", "in.md"),
        ("identifiers.md", "identifiers.md"),
        ("unmapped-name.md", "halt.md"),
    ] {
        fs::copy(samples.join(sample), dir.join(name)).unwrap();
    }
    // Release packaging identifies the binary by `<name> <version>` on the first line.
    let version = exits(&dir, 0, "--version");
    let first = String::from_utf8_lossy(&version.stdout);
    assert_eq!(first.lines().next(), Some(concat!("evatt ", env!("CARGO_PKG_VERSION"))));
    // A redact, verify and restore round trip, byte for byte, with a manifest
    // beside the redacted output.
    exits(&dir, 0, "redact --in in.md --map entities.json --out build/out.md");
    exits(&dir, 0, "verify --in build/out.md --map entities.json");
    exits(
        &dir,
        0,
        "restore --in build/out.md --map entities.json --out build/back.md",
    );
    assert_eq!(read(&dir, "in.md"), read(&dir, "build/back.md"));
    assert!(dir.join("build/out.md.manifest.json").is_file());
    disclosure_evidence(&dir);
    crlf_round_trip(&dir);
    refusals(&dir);
    // Nothing the demo produced left the map committable.
    git(&dir, "add -A");
    assert_eq!(git(&dir, "ls-files entities.json"), "");
    assert_eq!(git(&dir, "ls-files build/out.disclosure.json"), "");
    fs::remove_dir_all(&dir).unwrap();
}

/// Local evidence matches only the exact bytes and supplied context. No sender
/// is invoked, and a matching record does not authenticate disclosure permission.
fn disclosure_evidence(dir: &Path) {
    let record = "--record build/out.disclosure.json";
    exits(
        dir,
        0,
        &format!(
            "disclosure-record --in build/out.md {DISCLOSURE}tenant:sample-project --out build/out.disclosure.json"
        ),
    );
    exits(
        dir,
        0,
        &format!("disclosure-check --in build/out.md {DISCLOSURE}tenant:sample-project {record}"),
    );
    exits(
        dir,
        2,
        &format!("disclosure-check --in build/out.md {DISCLOSURE}other {record}"),
    );
    let mut changed = read(dir, "build/out.md");
    changed.push(b'\n');
    fs::write(dir.join("build/changed.md"), changed).unwrap();
    exits(
        dir,
        2,
        &format!("disclosure-check --in build/changed.md {DISCLOSURE}tenant:sample-project {record}"),
    );
}

/// A file that uses CRLF throughout comes back with CRLF intact.
fn crlf_round_trip(dir: &Path) {
    let input = read(dir, "in.md");
    let crlf: Vec<u8> = input
        .split_inclusive(|byte| *byte == b'\n')
        .flat_map(|line| [line.strip_suffix(b"\n").unwrap_or(line), b"\r\n"].concat())
        .collect();
    fs::write(dir.join("crlf.md"), &crlf).unwrap();
    exits(dir, 0, "redact --in crlf.md --map entities.json --out build/crlf.md");
    exits(
        dir,
        0,
        "restore --in build/crlf.md --map entities.json --out build/crlf-back.md",
    );
    assert_eq!(crlf, read(dir, "build/crlf-back.md"));
}

fn refusals(dir: &Path) {
    // verify exits 2 on a file that is not ready. Findings identify kinds and
    // line numbers without printing matched values.
    let verify = exits(dir, 2, "verify --in identifiers.md --map entities.json");
    let log = [verify.stdout, verify.stderr].concat();
    assert!(String::from_utf8_lossy(&log).contains("not ready to send"));
    // A halt exits 2, writes a triage file, and clears any stale output already
    // sitting at that path. The clean redact before it puts a stale output there.
    exits(dir, 0, "redact --in in.md --map entities.json --out build/halt.md");
    assert!(dir.join("build/halt.md").is_file());
    exits(dir, 2, "redact --in halt.md --map entities.json --out build/halt.md");
    assert!(!dir.join("build/halt.md").exists());
    assert!(!dir.join("build/halt.md.manifest.json").exists());
    assert!(dir.join("build/halt.md.triage.md").is_file());
    // --out refuses to be the map or the input, and refuses through the 2 paths
    // it derives as well. A map named map.triage.md is covered by the same
    // ignore rule as a triage file, and --out map derives that exact path.
    let before = read(dir, "entities.json");
    fs::copy(dir.join("entities.json"), dir.join("map.triage.md")).unwrap();
    exits(dir, 1, "redact --in in.md --map entities.json --out entities.json");
    exits(dir, 1, "redact --in in.md --map entities.json --out in.md");
    exits(dir, 1, "redact --in in.md --map map.triage.md --out map");
    assert_eq!(before, read(dir, "entities.json"));
}
