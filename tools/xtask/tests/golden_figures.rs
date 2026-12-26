// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Golden-figure gate over every tracked fixture.
//!
//! `golden_figures.snap` holds one line for each tracked CSV, JSON or text fixture: the
//! count and SHA-256 of its figures, then its path. A changed, added or removed figure
//! fails this test until the pull request replaces that fixture's line, so every figure
//! change is declared by exact path.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;

use regex::Regex;
use sha2::{Digest, Sha256};

const SNAPSHOT: &str = "tools/xtask/tests/golden_figures.snap";
/// The fixture folders and data extensions of evatt's fixture screen.
const FIXTURE_DIRS: [&str; 6] = ["corpus", "evaluation", "examples", "fixtures", "samples", "seeds"];
const DATA_EXTENSIONS: [&str; 3] = ["csv", "json", "txt"];
const FIGURE: &str = r"[-+]?[0-9]+(?:[_,][0-9]+)*(?:\.[0-9]+)?(?:[eE][-+]?[0-9]+)?";

fn is_fixture(path: &str) -> bool {
    let mut dirs: Vec<_> = path.split('/').collect();
    let name = dirs.pop().unwrap_or_default();
    name.rsplit_once('.')
        .is_some_and(|(_, extension)| DATA_EXTENSIONS.contains(&extension))
        && (dirs.first() == Some(&"contracts")
            || dirs.iter().any(|dir| FIXTURE_DIRS.contains(dir))
            || dirs.windows(2).any(|pair| pair == ["tests", "data"]))
}

/// The snapshot line for `path`: the count and SHA-256 of the figures in `text`.
fn snapshot_line(figure: &Regex, path: &str, text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let figures: Vec<&str> = figure.find_iter(&text).map(|found| found.as_str()).collect();
    let payload: String = figures.iter().flat_map(|found| [*found, "\n"]).collect();
    let digest: String = Sha256::digest(payload)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{} {digest}  {path}", figures.len())
}

#[test]
fn every_fixture_figure_matches_the_golden_snapshot() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let figure = Regex::new(FIGURE).expect("figure pattern");
    let listed = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["ls-files", "-z"])
        .output()
        .expect("git ls-files");
    assert!(listed.status.success(), "git ls-files failed");
    let actual: BTreeSet<String> = String::from_utf8(listed.stdout)
        .expect("UTF-8 paths")
        .split('\0')
        .filter(|path| is_fixture(path))
        .map(|path| {
            let text = fs::read_to_string(root.join(path)).unwrap_or_else(|error| panic!("{path}: {error}"));
            snapshot_line(&figure, path, &text)
        })
        .collect();
    let snapshot = fs::read_to_string(root.join(SNAPSHOT)).expect("golden snapshot");
    let expected: BTreeSet<String> = snapshot
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect();
    let stale = expected.difference(&actual).map(|line| format!("remove {line}"));
    let current = actual.difference(&expected).map(|line| format!("record {line}"));
    assert_eq!(
        stale.chain(current).collect::<Vec<_>>(),
        Vec::<String>::new(),
        "{SNAPSHOT}"
    );
}

#[test]
fn only_figures_in_fixture_data_change_a_snapshot_line() {
    assert!(is_fixture("contracts/xero-trial-balance-v1/schema.csv"));
    assert!(is_fixture("packages/p/examples/input.json"));
    assert!(is_fixture("packages/p/tests/data/float_repr.txt"));
    assert!(!is_fixture("packages/p/examples/demo.rs"));
    assert!(!is_fixture("packages/p/src/data.csv"));
    assert!(!is_fixture(SNAPSHOT));
    let figure = Regex::new(FIGURE).expect("figure pattern");
    let line = |text: &str| snapshot_line(&figure, "a.csv", text);
    assert_eq!(line("amount\r\n$1,200.00,-3.5\r\n"), line("total\n1,200.00,-3.5\n"));
    assert_ne!(line("amount\n1,200.00,-3.5\n"), line("amount\n1,200.01,-3.5\n"));
    assert!(line("amount\n1,200.00,-3.5\n").starts_with("2 "));
}
