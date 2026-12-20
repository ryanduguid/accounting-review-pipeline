// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;
use std::collections::HashMap;
use std::path::Path;

const EAA: &str = "packages/elizabeth-anne-alexander";
const EVATT: &str = "packages/evatt";
const XERO: &str = "packages/xero-trial-balance-export";
const GATE: &str = "packages/review-ready-gate";
const CLOSE: &str = "packages/monthly-close-control-plane";
const EXCEL: &str = "adapters/accounting-excel-toolkit";
const GRANT: &str = "apps/grant-acquittal-workpapers";
const POWER_BI: &str = "apps/australian-accounting-power-bi";
const XTASK: &str = "tools/xtask";
const EVERY: [&str; 9] = [EAA, EVATT, XERO, GATE, CLOSE, EXCEL, GRANT, POWER_BI, XTASK];

fn workflow(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.github/workflows")
        .join(name);
    std::fs::read_to_string(path).expect("workflow")
}

/// The indented `KEY: |` block a workflow passes to the selector, unindented.
fn env_block(text: &str, key: &str) -> String {
    let header = format!("{key}: |\n");
    let start = text.find(&header).unwrap_or_else(|| panic!("no {key} block")) + header.len();
    let indent = text[start..].len() - text[start..].trim_start_matches(' ').len();
    text[start..]
        .lines()
        .take_while(|line| line.len() > indent && line[..indent].trim().is_empty())
        .map(|line| format!("{}\n", line.trim()))
        .collect()
}

fn configured_ci_paths(name: &str) -> Vec<String> {
    env_block(&workflow(name), "CI_PATHS")
        .lines()
        .map(str::to_owned)
        .collect()
}

fn select(paths: &[&str], graph: &Graph, inert: &Graph) -> Vec<String> {
    select_components(&owned(paths), graph, inert)
        .into_iter()
        .map(str::to_owned)
        .collect()
}

fn owned(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

#[test]
fn matrix_and_selection_name_the_same_components() {
    let text = workflow("ci.yml");
    let graph = parse_components(&env_block(&text, "CI_COMPONENTS")).expect("graph");
    let names: Vec<&str> = graph.iter().map(|(name, _)| name.as_str()).collect();
    let floors = parse_floors(&env_block(&text, "CI_COVERAGE_FLOORS"), &graph).expect("floors");
    let floor_names: Vec<&str> = floors.iter().map(|(name, _)| name.as_str()).collect();
    let os_line = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("CI_MATRIX_OS:"))
        .expect("CI_MATRIX_OS");
    let oses = parse_oses(os_line.trim().trim_matches('"')).expect("oses");
    assert_eq!(names, floor_names);
    assert_eq!(names, EVERY);
    assert_eq!(oses, ["ubuntu-latest", "windows-latest"]);
    let full = rust_matrix_json(&names, &floors, &oses);
    let parsed: serde_json::Value = serde_json::from_str(&full).expect("valid matrix JSON");
    assert_eq!(parsed.as_array().expect("array").len(), EVERY.len() * 2);
}

/// The workflow's own CI_COMPONENTS and CI_INERT_PATHS: a stale local copy
/// would hide a lost dependent or a path listed as inert without proof.
fn ci_graphs() -> (Graph, Graph) {
    let text = workflow("ci.yml");
    let graph = parse_components(&env_block(&text, "CI_COMPONENTS")).expect("graph");
    let inert = parse_inert(&env_block(&text, "CI_INERT_PATHS"), &graph).expect("inert paths");
    (graph, inert)
}

#[test]
fn changed_paths_select_components_and_dependents() {
    let (graph, inert) = ci_graphs();
    let cases: [(&[&str], &[&str]); 22] = [
        (&["packages/evatt/src/lib.rs"], &[EVATT]),
        (&["packages/evatt/README.md"], &[EVATT]),
        // evatt's fixture screen reads every component's tracked fixtures.
        (&["packages/elizabeth-anne-alexander/src/main.rs"], &[EAA, EVATT]),
        (&["packages/xero-trial-balance-export/src/main.rs"], &[EVATT, XERO]),
        (
            &["packages/review-ready-gate/src/engine.rs"],
            &[EVATT, GATE, CLOSE, POWER_BI],
        ),
        (
            &["packages/review-ready-gate/examples/x/clients.csv"],
            &[EVATT, GATE, CLOSE, POWER_BI],
        ),
        (
            &["packages/monthly-close-control-plane/src/mcp.rs"],
            &[EVATT, CLOSE, POWER_BI],
        ),
        (&["adapters/accounting-excel-toolkit/samples/x.csv"], &[EVATT, EXCEL]),
        (&["apps/grant-acquittal-workpapers/src/main.rs"], &[EVATT, GRANT]),
        (&["apps/australian-accounting-power-bi/src/main.rs"], &[EVATT, POWER_BI]),
        (
            &["apps/grant-acquittal-workpapers/a.rs", "packages/evatt/b.rs"],
            &[EVATT, GRANT],
        ),
        (&["tools/xtask/src/main.rs"], &[EVATT, XTASK]),
        (&["packages/evatt/a.rs", "uv.lock"], &EVERY),
        (&[".github/workflows/ci.yml"], &EVERY),
        (&[".github/ci/evatt/smoke.sh"], &EVERY),
        (&["tests/support/child_profile.rs"], &EVERY),
        (&["tests/joined-conformance/Cargo.lock"], &EVERY),
        (&["contracts/xero-trial-balance-v1/schema.json"], &EVERY),
        (&["fuzz/Cargo.toml"], &EVERY),
        (&["README.md"], &EVERY),
        (&["packages/evatt-copy/src/lib.rs"], &EVERY),
        (&[], &EVERY),
    ];
    for (paths, expected) in cases {
        assert_eq!(select(paths, &graph, &inert), owned(expected), "{paths:?}");
    }
}

#[test]
fn inert_paths_select_only_the_components_that_read_them() {
    let (graph, inert) = ci_graphs();
    let cases: [(&[&str], &[&str]); 7] = [
        // A listed inert path selects only tools/xtask, whose tests read the docs.
        (&[".sonarcloud.properties"], &[XTASK]),
        (
            &["llms.txt", "IMPORTS.md", "docs/prompts/bas-gst-readiness.md"],
            &[XTASK],
        ),
        (
            &["docs/crates-io.md", "packages/review-ready-gate/src/engine.rs"],
            &[EVATT, GATE, CLOSE, POWER_BI, XTASK],
        ),
        (&["llms.txt", "justfile"], &EVERY),
        (&["docs-old/ai-register-entries.md"], &EVERY),
        (&["IMPORTS.md.bak"], &EVERY),
        // evatt's fixture screen reads any tracked file under an examples folder.
        (&["docs/examples/x.md"], &EVERY),
    ];
    for (paths, expected) in cases {
        assert_eq!(select(paths, &graph, &inert), owned(expected), "{paths:?}");
    }
}

#[test]
fn component_lines_parse_like_the_python_reader() {
    let graph = parse_components("a: b\n\n  b  \na: \n").expect("graph");
    assert_eq!(graph, vec![("a".to_owned(), vec![]), ("b".to_owned(), vec![])]);
    let graph = parse_components("a:\nb: a  a\n").expect("graph");
    assert_eq!(select(&["a/x"], &graph, &Graph::new()), owned(&["a"]));
    assert_eq!(select(&["b/x"], &graph, &Graph::new()), owned(&["a", "b"]));
}

#[test]
fn inert_lines_name_known_components_and_match_like_fnmatchcase() {
    let graph = parse_components("a:\nb: a\n").expect("graph");
    let inert = parse_inert("\n x.md :  b b \nd/*.md: a\n", &graph).expect("inert");
    assert_eq!(
        inert,
        vec![
            ("x.md".to_owned(), vec!["b".to_owned(), "b".to_owned()]),
            ("d/*.md".to_owned(), vec!["a".to_owned()]),
        ]
    );
    assert_eq!(select(&["x.md"], &graph, &inert), owned(&["b"]));
    assert_eq!(select(&["d/e/f.md", "x.md"], &graph, &inert), owned(&["a", "b"]));
    assert_eq!(select(&["d.md"], &graph, &inert), owned(&["a", "b"]));
    for line in ["x.md", "x.md:", "x.md: c", "x.md: a c", "d/[ab].md: a"] {
        assert_eq!(
            parse_inert(line, &graph),
            Err(format!(
                "CI_INERT_PATHS line needs a pattern without '[' and known components: {line:?}"
            ))
        );
    }
    assert_eq!(
        run_with(&[("CI_COMPONENTS", "a:\n"), ("CI_INERT_PATHS", "x.md: b\n")]),
        Err("CI_INERT_PATHS line needs a pattern without '[' and known components: \"x.md: b\"".to_owned())
    );
}

#[test]
fn unknown_dependent_fails() {
    let error = parse_components("packages/evatt: packages/missing other packages/missing\n").expect_err("unknown");
    assert_eq!(
        error,
        "CI_COMPONENTS names unknown dependents: ['other', 'packages/missing']"
    );
}

#[test]
fn wildcards_match_like_fnmatchcase() {
    let cases = [
        ("a/b/c.rs", "a/**", true),
        ("a/b/c.rs", "a/*.rs", true),
        ("a.rs", "?.rs", true),
        ("ab.rs", "?.rs", false),
        ("A.rs", "a.rs", false),
        ("x/differential_y", "x/differential*", true),
        ("x/probe_a.rs", "x/probe*.rs", true),
        ("x/probe_a.rs.bak", "x/probe*.rs", false),
        ("abcbd", "a*b*d", true),
        ("abcbe", "a*b*d", false),
        ("", "", true),
        ("", "*", true),
        ("a", "", false),
    ];
    for (path, pattern, expected) in cases {
        assert_eq!(matches(&[path.to_owned()], &[pattern]), expected, "{path} {pattern}");
    }
    assert!(!matches(&[], &["*"]));
}

#[test]
fn shared_paths_run_and_unrelated_paths_skip() {
    // The workflow's own CI_PATHS, not a copy of it: a local list stayed green
    // when the workflow dropped a pattern, and CI then skipped those checks.
    let patterns = configured_ci_paths("joined-conformance.yml");
    for required in [
        ".github/**",
        "uv.lock",
        "contracts/xero-trial-balance-v1/**",
        "tools/xtask/**",
    ] {
        assert!(patterns.iter().any(|p| p == required), "{required}");
    }
    let patterns: Vec<&str> = patterns.iter().map(String::as_str).collect();
    for path in [
        "tools/xtask/src/select_paths.rs",
        "uv.lock",
        "contracts/xero-trial-balance-v1/schema.json",
    ] {
        assert!(matches(&[path.to_owned()], &patterns), "{path}");
    }
    assert!(!matches(&["docs/note.md".to_owned()], &patterns));
    assert!(!matches(&[], &patterns));
}

#[test]
fn gated_workflows_select_their_former_trigger_paths() {
    // These workflows dropped on.pull_request.paths for a changes job, so their
    // CI_PATHS must still select every path the trigger filter selected.
    for (name, paths) in [
        (
            "devcontainer.yml",
            &[
                ".devcontainer/devcontainer.json",
                ".github/workflows/devcontainer.yml",
                "uv.lock",
            ][..],
        ),
        (
            "reviewer-quick-start.yml",
            &[
                "packages/monthly-close-control-plane/docs/reviewer-quick-start.md",
                ".github/workflows/reviewer-quick-start.yml",
            ],
        ),
    ] {
        let patterns = configured_ci_paths(name);
        let patterns: Vec<&str> = patterns.iter().map(String::as_str).collect();
        for path in paths {
            assert!(matches(&[(*path).to_owned()], &patterns), "{name}: {path}");
        }
        assert!(!matches(&["docs/note.md".to_owned()], &patterns), "{name}");
    }
}

#[test]
fn json_list_matches_python_json_dumps() {
    assert_eq!(json_list(&[]), "[]");
    assert_eq!(
        json_list(&["packages/evatt", "apps/x"]),
        r#"["packages/evatt", "apps/x"]"#
    );
    assert_eq!(
        json_list(&["q\"\\\n\r\t\x08\x0c\x01\x7fé😀"]),
        r#"["q\"\\\n\r\t\b\f\u0001\u007f\u00e9\ud83d\ude00"]"#
    );
}

fn run_with(vars: &[(&str, &str)]) -> Result<String, String> {
    let vars: HashMap<String, String> = vars.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
    run(&|name| vars.get(name).cloned())
}

#[test]
fn unknown_base_runs_checks() {
    for base in ["", &"0".repeat(40), "missing-commit"] {
        assert_eq!(
            run_with(&[("CI_BASE", base), ("CI_PATHS", "packages/evatt/**")]),
            Ok("run=true\n".to_owned())
        );
    }
    assert_eq!(
        run_with(&[("CI_COMPONENTS", "packages/evatt:\napps/x:\n")]),
        Ok("components=[\"packages/evatt\", \"apps/x\"]\n".to_owned())
    );
}

#[test]
fn missing_or_unsupported_patterns_fail() {
    assert_eq!(run_with(&[]), Err("CI_PATHS is not set".to_owned()));
    for empty in ["", "\n\n"] {
        let expected = Err("CI_PATHS must include at least one path pattern".to_owned());
        assert_eq!(run_with(&[("CI_PATHS", empty)]), expected);
    }
    // A line of spaces is a pattern, as in Python; with no base everything runs.
    assert_eq!(run_with(&[("CI_PATHS", "  \n")]), Ok("run=true\n".to_owned()));
    assert_eq!(
        run_with(&[("CI_PATHS", "a/**\nb/[ab]*")]),
        Err("CI_PATHS pattern \"b/[ab]*\" uses '[', which this selector does not support".to_owned())
    );
    assert_eq!(
        run_with(&[("CI_COMPONENTS", "a: b\n")]),
        Err("CI_COMPONENTS names unknown dependents: ['b']".to_owned())
    );
}

#[test]
fn rust_matrix_emits_selected_entries() {
    let components = "packages/evatt:\napps/x: packages/evatt\n";
    let floors = "\npackages/evatt: 96\napps/x: 72\n";
    assert_eq!(
        run_with(&[
            ("CI_COMPONENTS", components),
            ("CI_COVERAGE_FLOORS", floors),
            ("CI_MATRIX_OS", "ubuntu-latest windows-latest"),
        ]),
        Ok(concat!(
            "components=[\"packages/evatt\", \"apps/x\"]\n",
            "rust_matrix=[",
            "{\"os\": \"ubuntu-latest\", \"package_dir\": \"packages/evatt\", \"coverage_floor\": 96}, ",
            "{\"os\": \"ubuntu-latest\", \"package_dir\": \"apps/x\", \"coverage_floor\": 72}, ",
            "{\"os\": \"windows-latest\", \"package_dir\": \"packages/evatt\", \"coverage_floor\": 96}, ",
            "{\"os\": \"windows-latest\", \"package_dir\": \"apps/x\", \"coverage_floor\": 72}",
            "]\n"
        )
        .to_owned())
    );
}

#[test]
fn rust_matrix_refuses_invalid_floors_and_oses() {
    let components = "packages/evatt:\napps/x: packages/evatt\n";
    let floors = "packages/evatt: 96\napps/x: 72\n";
    let cases = [
        (
            "packages/evatt\n",
            "ubuntu-latest",
            "CI_COVERAGE_FLOORS line missing ':': \"packages/evatt\"",
        ),
        (
            "packages/evatt: 101\napps/x: 72\n",
            "ubuntu-latest",
            "CI_COVERAGE_FLOORS invalid floor for 'packages/evatt': \"101\"",
        ),
        (
            "packages/evatt: 96\npackages/evatt: 97\n",
            "ubuntu-latest",
            "CI_COVERAGE_FLOORS names 'packages/evatt' more than once",
        ),
        (
            "packages/evatt: 96\napps/other: 50\n",
            "ubuntu-latest",
            "CI_COVERAGE_FLOORS names unknown component 'apps/other'",
        ),
        (
            "packages/evatt: 96\n",
            "ubuntu-latest",
            "CI_COVERAGE_FLOORS omits components: ['apps/x']",
        ),
        (floors, "  ", "CI_MATRIX_OS must include at least one runner"),
        (
            floors,
            "ubuntu-latest ubuntu-latest",
            "CI_MATRIX_OS names 'ubuntu-latest' more than once",
        ),
    ];
    for (floor_spec, os_spec, expected) in cases {
        assert_eq!(
            run_with(&[
                ("CI_COMPONENTS", components),
                ("CI_COVERAGE_FLOORS", floor_spec),
                ("CI_MATRIX_OS", os_spec),
            ]),
            Err(expected.to_owned())
        );
    }
}
