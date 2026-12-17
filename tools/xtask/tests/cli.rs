// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! The workflows read only the exit code, stdout for `$GITHUB_OUTPUT` and one stderr line.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn xtask(dir: &Path, args: &[&str], vars: &[(&str, &str)]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_xtask"));
    command.current_dir(dir).args(args);
    for name in [
        "CI_BASE",
        "CI_HEAD",
        "CI_PATHS",
        "CI_COMPONENTS",
        "CI_COVERAGE_FLOORS",
        "CI_MATRIX_OS",
    ] {
        command.env_remove(name);
    }
    command.envs(vars.iter().copied()).output().expect("xtask")
}

fn refused(output: &Output, message: &str) {
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(String::from_utf8_lossy(&output.stderr), format!("xtask: {message}\n"));
}

fn git(dir: &Path, args: &[&str], input: Option<&str>) -> String {
    let mut child = Command::new("git")
        .current_dir(dir)
        .args(args)
        .envs([
            ("GIT_AUTHOR_NAME", "t"),
            ("GIT_AUTHOR_EMAIL", "t@t"),
            ("GIT_COMMITTER_NAME", "t"),
            ("GIT_COMMITTER_EMAIL", "t@t"),
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("git");
    if let Some(text) = input {
        std::io::Write::write_all(child.stdin.as_mut().expect("stdin"), text.as_bytes()).expect("write");
    }
    let output = child.wait_with_output().expect("git");
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8(output.stdout).expect("utf-8").trim().to_owned()
}

/// Commit the index with `parents` and return the commit id.
fn commit(dir: &Path, parents: &[&str]) -> String {
    let tree = git(dir, &["write-tree"], None);
    let mut args = vec!["commit-tree", tree.as_str(), "-m", "fixture"];
    for parent in parents {
        args.extend(["-p", parent]);
    }
    git(dir, &args, None)
}

/// A repository whose 2 commits move one file between components.
fn moved_file_repository() -> (PathBuf, String, String) {
    let dir = std::env::temp_dir().join(format!("xtask-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("repository");
    git(&dir, &["init", "--quiet"], None);
    let blob = git(
        &dir,
        &["hash-object", "-w", "--stdin"],
        Some(
            "synthetic fixture
",
        ),
    );
    let source = "packages/review-ready-gate/example.py";
    git(
        &dir,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("100644,{blob},{source}"),
        ],
        None,
    );
    let before = commit(&dir, &[]);
    git(&dir, &["update-index", "--force-remove", source], None);
    let destination = format!("100644,{blob},packages/evatt/example.py");
    git(&dir, &["update-index", "--add", "--cacheinfo", &destination], None);
    let after = commit(&dir, &[&before]);
    (dir, before, after)
}

#[test]
fn a_move_selects_both_components_and_a_failed_diff_is_an_error() {
    let (dir, before, after) = moved_file_repository();
    let components = "packages/evatt:\npackages/review-ready-gate: packages/evatt\napps/x:\n";
    let range = [("CI_BASE", before.as_str()), ("CI_HEAD", after.as_str())];
    let output = xtask(
        &dir,
        &["select-paths"],
        &[range[0], range[1], ("CI_COMPONENTS", components)],
    );
    assert!(output.status.success());
    assert_eq!(
        output.stdout,
        b"components=[\"packages/evatt\", \"packages/review-ready-gate\"]\n"
    );
    let floors = "packages/evatt: 96\npackages/review-ready-gate: 97\napps/x: 72\n";
    let matrix_output = xtask(
        &dir,
        &["select-paths"],
        &[
            range[0],
            range[1],
            ("CI_COMPONENTS", components),
            ("CI_COVERAGE_FLOORS", floors),
            ("CI_MATRIX_OS", "ubuntu-latest windows-latest"),
        ],
    );
    assert!(matrix_output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&matrix_output.stdout),
        concat!(
            "components=[\"packages/evatt\", \"packages/review-ready-gate\"]\n",
            "rust_matrix=[",
            "{\"os\": \"ubuntu-latest\", \"package_dir\": \"packages/evatt\", \"coverage_floor\": 96}, ",
            "{\"os\": \"ubuntu-latest\", \"package_dir\": \"packages/review-ready-gate\", \"coverage_floor\": 97}, ",
            "{\"os\": \"windows-latest\", \"package_dir\": \"packages/evatt\", \"coverage_floor\": 96}, ",
            "{\"os\": \"windows-latest\", \"package_dir\": \"packages/review-ready-gate\", \"coverage_floor\": 97}",
            "]\n"
        )
    );
    for (pattern, selected) in [
        ("packages/review-ready-gate/**", true),
        ("packages/evatt/**", true),
        ("apps/**", false),
    ] {
        let output = xtask(&dir, &["select-paths"], &[range[0], range[1], ("CI_PATHS", pattern)]);
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            format!("run={selected}\n"),
            "{pattern}"
        );
    }
    let output = xtask(
        &dir,
        &["select-paths"],
        &[range[0], ("CI_HEAD", "no-such-revision"), ("CI_PATHS", "a/**")],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.starts_with(&format!("xtask: git diff {before} no-such-revision failed: ")),
        "{stderr}"
    );
    assert_eq!(stderr.lines().count(), 1);
    std::fs::remove_dir_all(&dir).expect("clean up");
}

#[test]
fn a_missing_git_is_an_error() {
    let output = xtask(
        Path::new(env!("CARGO_MANIFEST_DIR")),
        &["select-paths"],
        &[("PATH", ""), ("CI_BASE", "HEAD"), ("CI_PATHS", "a/**")],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).starts_with("xtask: git: "));
}

#[test]
fn usage_and_missing_patterns_are_one_line_errors() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let usage = "usage: xtask select-paths | xtask check-ca-bundle [PACKAGE_DIR]";
    refused(&xtask(here, &[], &[]), usage);
    refused(&xtask(here, &["select-paths", "extra"], &[]), usage);
    refused(&xtask(here, &["select-paths"], &[]), "CI_PATHS is not set");
    let output = xtask(here, &["select-paths"], &[("CI_PATHS", "packages/evatt/**")]);
    assert_eq!(output.stdout, b"run=true\n");
}

#[cfg(feature = "ca-bundle")]
#[test]
fn ca_bundle_argument_and_missing_file_errors_are_single_lines() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    refused(
        &xtask(here, &["check-ca-bundle", "first", "second"], &[]),
        "expected at most one PACKAGE_DIR",
    );
    let output = xtask(here, &["check-ca-bundle"], &[]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.starts_with("xtask: packages/xero-trial-balance-export"),
        "{stderr}"
    );
    assert_eq!(stderr.lines().count(), 1);
}
