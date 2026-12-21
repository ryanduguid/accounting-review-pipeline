// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Gate pin consistency and moved-gate occupied-destination contract tests.
//!
//! Replaces `tests/test_ci_gates.py`.

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::Output;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use regex::Regex;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;

const OLD_GATE: &str = "pipeline-gates";
const NEEDS: &str = "    needs: [dependency-audit, release-preflight, changes, rust, macos-mccp, python-coverage, windows-workspace, upload-coverage]\n";
const DESTINATION: &str = "devcontainer.yml";

static NEXT_TMP: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let id = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("{prefix}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &Path) -> String {
    fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
        .replace("\r\n", "\n")
}

fn job_ids(text: &str) -> Vec<String> {
    let (_, jobs) = text.split_once("\njobs:\n").expect("jobs section");
    let mut ids: Vec<String> = jobs
        .lines()
        .filter(|line| {
            line.starts_with("  ")
                && !line.starts_with("   ")
                && line.ends_with(':')
                && !line.trim_start().starts_with('#')
        })
        .map(|line| line[2..line.len() - 1].to_owned())
        .collect();
    ids.sort();
    ids
}

fn scrub_env(cmd: &mut Command, home: &Path) {
    cmd.env_clear();
    for key in ["PATH", "TEMP", "TMP", "SYSTEMROOT", "WINDIR"] {
        if let Some(val) = env::var_os(key) {
            cmd.env(key, val);
        }
    }
    cmd.env("HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" });
}

fn git_cmd(repo: &Path, home: &Path, args: &[&str]) {
    let mut cmd = Command::new("git");
    cmd.args(args).current_dir(repo);
    scrub_env(&mut cmd, home);
    let status = cmd.status().expect("spawn git");
    assert!(status.success(), "git {args:?} failed: {status}");
}

fn build_moved_head(declaration: &str) -> (String, Vec<String>) {
    let base = read(&root().join(".github/workflows/ci.yml"));
    let (_, aggregate_raw) = base.split_once(&format!("\n  {OLD_GATE}:\n")).expect("old gate block");
    assert!(aggregate_raw.contains(NEEDS));
    let aggregate = aggregate_raw.replacen(NEEDS, "", 1);
    let kept = job_ids(&read(&root().join(".github/workflows").join(DESTINATION)));
    let stubs: String = kept
        .iter()
        .map(|job| format!("  {job}:\n    runs-on: ubuntu-latest\n    steps:\n      - run: true\n"))
        .collect();
    let head = format!(
        "# removed-jobs: {declaration}\nname: ci\n\non: pull_request\n\njobs:\n{stubs}\
         \x20 replacement:\n    name: {OLD_GATE}\n    needs: [{}]\n{aggregate}",
        kept.join(", ")
    );
    (head, kept)
}

fn git_commit(repo: &Path, home: &Path, message: &str) {
    git_cmd(
        repo,
        home,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            message,
        ],
    );
}

fn setup_moved_repo(repo: &Path, home: &Path, head: &str) {
    let workflows = repo.join(".github/workflows");
    fs::create_dir_all(&workflows).expect("workflows dir");
    fs::create_dir_all(home).expect("home dir");
    for entry in fs::read_dir(root().join(".github/workflows")).expect("read workflows") {
        let src = entry.expect("entry").path();
        if src.extension().and_then(|e| e.to_str()) == Some("yml") {
            let name = src.file_name().expect("file name");
            fs::copy(&src, workflows.join(name)).expect("copy workflow");
        }
    }
    git_cmd(repo, home, &["init", "--quiet", "--initial-branch=main"]);
    git_cmd(repo, home, &["add", "--", ".github/workflows"]);
    git_commit(repo, home, "Base fixture");
    git_cmd(repo, home, &["checkout", "--quiet", "-b", "change"]);
    fs::remove_file(workflows.join("ci.yml")).expect("remove ci.yml");
    fs::write(workflows.join(DESTINATION), head).expect("write destination");
    git_cmd(repo, home, &["add", "--all", "--", ".github/workflows"]);
    git_commit(repo, home, "Move fixture");
    git_cmd(repo, home, &["checkout", "--quiet", "main"]);
    fs::write(repo.join(".github/first-parent-control.txt"), "base advances\n").expect("advance");
    git_cmd(repo, home, &["add", "--", ".github/first-parent-control.txt"]);
    git_commit(repo, home, "Advance base fixture");
    git_cmd(
        repo,
        home,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "merge",
            "--quiet",
            "--no-ff",
            "change",
            "-m",
            "Synthetic pull request merge",
        ],
    );
}

fn run_fixture(binary: &str, declaration: &str) -> Output {
    let (head, kept) = build_moved_head(declaration);
    let temp = TempDir::new("xtask-ci-gates");
    let repo = temp.path().join("repo");
    let home = temp.path().join("home");
    setup_moved_repo(&repo, &home, &head);
    let results: Map<String, Value> = kept
        .into_iter()
        .map(|job| (job, json!({ "result": "success" })))
        .collect();
    let mut cmd = Command::new(binary);
    cmd.args([
        "check-gates",
        &format!(".github/workflows/{DESTINATION}"),
        "replacement",
        "--no-results",
        "--exempt",
        "codecov",
    ])
    .current_dir(&repo);
    scrub_env(&mut cmd, &home);
    cmd.env("GITHUB_EVENT_NAME", "pull_request")
        .env("RESULTS", Value::Object(results).to_string())
        .output()
        .expect("run release-policy")
}

fn release_policy_binary() -> Option<String> {
    env::var("RELEASE_POLICY").ok().filter(|v| !v.is_empty())
}

#[test]
fn declared_source_removals_are_accepted() {
    let Some(binary) = release_policy_binary() else {
        return;
    };
    let output = run_fixture(
        &binary,
        concat!(
            "dependency-audit, release-preflight, rust, macos-mccp, python-coverage, ",
            "windows-workspace, upload-coverage, pipeline-gates",
        ),
    );
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn undeclared_source_removal_still_fails() {
    let Some(binary) = release_policy_binary() else {
        return;
    };
    let output = run_fixture(
        &binary,
        concat!(
            "dependency-audit, release-preflight, rust, macos-mccp, python-coverage, ",
            "upload-coverage, pipeline-gates",
        ),
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("windows-workspace"), "{stderr}");
}

#[test]
fn every_copy_of_the_pin_is_identical() {
    let patterns = [
        ("version", Regex::new(r"(?m)^\s*POLICY_VERSION: (.+)$").expect("re")),
        ("sha256", Regex::new(r"(?m)^\s*POLICY_SHA256: (.+)$").expect("re")),
        (
            "archive",
            Regex::new(r#"(?m)^\s*archive=("\$RUNNER_TEMP/release-policy-.+)$"#).expect("re"),
        ),
        (
            "url",
            Regex::new(r#"(?m)^\s*"(https://github\.com/ryanduguid/release-policy/releases/download/.+)"\s*\\?$"#)
                .expect("re"),
        ),
    ];
    let mut workflows: Vec<PathBuf> = fs::read_dir(root().join(".github/workflows"))
        .expect("workflows")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("yml"))
        .collect();
    workflows.sort();
    let mut found: Vec<(&str, Vec<(String, String)>)> = patterns.iter().map(|(name, _)| (*name, Vec::new())).collect();
    for path in &workflows {
        let text = read(path);
        let file = path.file_name().expect("name").to_string_lossy().into_owned();
        for ((_, re), (_, hits)) in patterns.iter().zip(found.iter_mut()) {
            for cap in re.captures_iter(&text) {
                hits.push((file.clone(), cap[1].trim_end_matches('\r').to_owned()));
            }
        }
    }
    let copies = found[1].1.len();
    assert!(copies > 1, "expected multiple pin copies, found {copies}");
    for (name, entries) in &found {
        assert_eq!(entries.len(), copies, "{name}: every copy needs one {name} literal");
        let unique: BTreeSet<&str> = entries.iter().map(|(_, v)| v.as_str()).collect();
        assert_eq!(unique.len(), 1, "{name} differs between copies: {entries:?}");
    }
}
