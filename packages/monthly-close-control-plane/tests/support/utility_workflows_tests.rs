// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::temp;
use super::*;
use std::cell::RefCell;

/// Runs real commands but reports every tool as installed, so tests that
/// are not about tool lookup pass on hosts without uv.
struct HostOps;

impl Ops for HostOps {
    fn which(&self, _tool: &str) -> bool {
        true
    }
    fn run(
        &self,
        command: &[String],
        cwd: &Path,
        env_vars: &[(String, String)],
        timeout_secs: f64,
    ) -> Result<Captured, CaptureError> {
        SystemOps.run(command, cwd, env_vars, timeout_secs)
    }
}

fn sys_ops() -> HostOps {
    HostOps
}

type StubHandler =
    Box<dyn Fn(&[String], &Path, &[(String, String)], f64) -> Result<Captured, CaptureError>>;
type SeenCall = (Vec<String>, Vec<(String, String)>);

struct StubOps {
    missing_tool: Option<&'static str>,
    handler: StubHandler,
    seen: RefCell<Vec<SeenCall>>,
}

impl Ops for StubOps {
    fn which(&self, tool: &str) -> bool {
        self.missing_tool != Some(tool)
    }
    fn run(
        &self,
        command: &[String],
        cwd: &Path,
        env_vars: &[(String, String)],
        timeout_secs: f64,
    ) -> Result<Captured, CaptureError> {
        self.seen
            .borrow_mut()
            .push((command.to_vec(), env_vars.to_vec()));
        (self.handler)(command, cwd, env_vars, timeout_secs)
    }
}

fn init_git_repo(root: &Path) {
    let ops = sys_ops();
    git_output(&ops, root, &["init"]).unwrap();
}

fn seed_wip_and_fpa_only(root: &Path) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let accounting = root.join("accounting");
    let wip = accounting.join("packages/the-wip-tally");
    let fpa = root.join("fpa");
    for project in [&wip, &fpa] {
        fs::create_dir_all(project).unwrap();
        fs::write(project.join("pyproject.toml"), "[project]\n").unwrap();
    }
    let close = root.join("repo/packages/close");
    fs::create_dir_all(&close).unwrap();
    fs::write(close.join("Cargo.toml"), "[package]\n").unwrap();
    (close, fpa, accounting, wip)
}

#[test]
fn missing_companion_fails_before_creating_outputs() {
    let temp = temp::TempDir::new();
    let (close, fpa, accounting, _) = seed_wip_and_fpa_only(&temp.0);
    let ops = sys_ops();
    let output = temp.join("output");
    let envs = temp.join("environments");
    let err = prepare(
        &ops,
        &close,
        &output,
        &fpa,
        Some(&accounting),
        None,
        Some(&envs),
        "job-cash",
    )
    .err()
    .unwrap();
    assert!(
        err.contains("job_to_cash.py") && err.contains("#236"),
        "{err}"
    );
    assert!(!output.exists() && !envs.exists());
}

#[test]
fn dest_guards_fail_before_creating_outputs() {
    let temp = temp::TempDir::new();
    let (close, fpa, _, _) = seed_wip_and_fpa_only(&temp.0);
    let ops = sys_ops();
    assert!(
        prepare(
            &ops,
            &close,
            &temp.join("new"),
            &fpa,
            None,
            None,
            None,
            "all"
        )
        .is_err()
    );
    assert!(
        prepare(
            &ops,
            &close,
            &fpa.join("generated"),
            &fpa,
            None,
            None,
            None,
            "quarter"
        )
        .is_err()
    );
    let existing = temp.join("existing");
    fs::create_dir(&existing).unwrap();
    assert!(prepare(&ops, &close, &existing, &fpa, None, None, None, "quarter").is_err());
}

#[test]
fn fresh_environments_cannot_overlap_outputs() {
    let temp = temp::TempDir::new();
    let close = temp.join("repo/packages/close");
    let fpa = temp.join("fpa");
    fs::create_dir_all(&close).unwrap();
    fs::write(close.join("Cargo.toml"), "[package]\n").unwrap();
    fs::create_dir_all(&fpa).unwrap();
    fs::write(fpa.join("pyproject.toml"), "[project]\n").unwrap();
    let output = temp.join("results");
    for envs in [output.clone(), output.join("envs"), temp.0.clone()] {
        let err = prepare(
            &sys_ops(),
            &close,
            &output,
            &fpa,
            None,
            None,
            Some(&envs),
            "quarter",
        )
        .err()
        .unwrap();
        assert!(err.contains("separate new directory"), "{err}");
    }
}

#[test]
fn provenance_uses_workspace_lock_and_tracks_uncommitted_and_deleted_sources() {
    let temp = temp::TempDir::new();
    init_git_repo(&temp.0);
    fs::write(
        temp.join("pyproject.toml"),
        "[tool.uv.workspace]\nmembers = [\"packages/*\"]\n",
    )
    .unwrap();
    fs::write(temp.join("uv.lock"), "workspace resolution").unwrap();
    let child = temp.join("packages/component");
    fs::create_dir_all(&child).unwrap();
    fs::write(
        child.join("pyproject.toml"),
        "[project]\nname = \"component\"\n",
    )
    .unwrap();
    fs::write(child.join("uv.lock"), "standalone resolution").unwrap();
    let source = child.join("example.py");
    fs::write(&source, "first = 1\n").unwrap();
    let ops = sys_ops();
    let before = project_evidence(&ops, &child).unwrap();
    assert!(before.at("lockfile").is_str("uv.lock") && before.at("lock_scope").is_str("workspace"));
    assert!(matches!(before.at("revision"), Json::Null));
    fs::write(&source, "first = 2\n").unwrap();
    let after = project_evidence(&ops, &child).unwrap();
    assert_ne!(
        before
            .at("source_sha256")
            .at("packages/component/example.py")
            .as_pystr(),
        after
            .at("source_sha256")
            .at("packages/component/example.py")
            .as_pystr()
    );
    git_output(
        &ops,
        &temp.0,
        &["add", "--", "packages/component/example.py"],
    )
    .unwrap();
    fs::remove_file(&source).unwrap();
    let removed = project_evidence(&ops, &child).unwrap();
    assert!(
        removed
            .at("source_sha256")
            .get("packages/component/example.py")
            .is_none()
    );
}

#[test]
fn native_project_provenance_uses_cargo_lock_and_missing_lock_fails() {
    let temp = temp::TempDir::new();
    init_git_repo(&temp.0);
    fs::write(
        temp.join("pyproject.toml"),
        "[tool.uv.workspace]\nmembers = [\"packages/*\"]\n",
    )
    .unwrap();
    fs::write(temp.join("uv.lock"), "Python workspace resolution").unwrap();
    let native = temp.join("packages/native");
    fs::create_dir_all(&native).unwrap();
    fs::write(native.join("Cargo.toml"), "[package]\nname = \"fixture\"\n").unwrap();
    fs::write(native.join("Cargo.lock"), "Native resolution").unwrap();
    let ops = sys_ops();
    let ev = project_evidence(&ops, &native).unwrap();
    assert!(
        ev.at("lockfile").is_str("packages/native/Cargo.lock")
            && ev.at("lock_scope").is_str("project")
    );
    fs::remove_file(native.join("Cargo.lock")).unwrap();
    assert!(
        project_evidence(&ops, &native)
            .unwrap_err()
            .contains("Missing authoritative lockfile")
    );
}

#[test]
fn command_timeout_stops_process_tree() {
    let temp = temp::TempDir::new();
    let cmd = if cfg!(windows) {
        vec![
            "cmd".to_owned(),
            "/C".to_owned(),
            "echo ready & ping -n 10 127.0.0.1 >NUL".to_owned(),
        ]
    } else {
        vec![
            "sh".to_owned(),
            "-c".to_owned(),
            "echo ready; sleep 10".to_owned(),
        ]
    };
    // A busy Windows runner can take more than 150 ms to start cmd.exe
    // and print the marker. The ping still runs for about 9 seconds.
    let timeout = if cfg!(windows) { 2.0 } else { 0.15 };
    let err = captured(&cmd, &temp.0, &[], timeout).unwrap_err();
    assert!(
        matches!(err, CaptureError::Timeout { ref stdout, .. } if stdout.contains("ready")),
        "{err:?}"
    );
    let pidfile = temp.join("pid");
    let (cmd, env_vars) = pyprocess::tests::tree_command("parent-waits", &pidfile);
    let err = captured(&cmd, &temp.0, &env_vars, 5.0).unwrap_err();
    assert!(matches!(err, CaptureError::Timeout { .. }), "{err:?}");
    pyprocess::tests::assert_tree_gone(&pidfile);
}

/// A child that exits whilst its grandchild holds the pipes times out as
/// Python's `communicate` does, at the deadline, and leaves nothing running.
#[test]
fn capture_is_bounded_when_a_descendant_holds_the_pipes() {
    let temp = temp::TempDir::new();
    let pidfile = temp.join("pid");
    let (cmd, env_vars) = pyprocess::tests::tree_command("parent-exits", &pidfile);
    let started = std::time::Instant::now();
    let err = captured(&cmd, &temp.0, &env_vars, 5.0).unwrap_err();
    assert!(
        started.elapsed().as_secs_f64() < 15.0,
        "{:?}",
        started.elapsed()
    );
    assert!(matches!(err, CaptureError::Timeout { .. }), "{err:?}");
    pyprocess::tests::assert_tree_gone(&pidfile);
}

#[test]
fn native_wip_requires_job_to_cash_rs() {
    let temp = temp::TempDir::new();
    let (close, fpa, acc, _) = seed_all_tree(&temp.0);
    let wip = acc.join("packages/the-wip-tally");
    let out = temp.join("out");
    assert!(
        prepare(
            &sys_ops(),
            &close,
            &out,
            &fpa,
            Some(&acc),
            None,
            None,
            "job-cash"
        )
        .is_ok()
    );
    fs::remove_file(wip.join("examples/job_to_cash.rs")).unwrap();
    assert!(
        prepare(
            &sys_ops(),
            &close,
            &out,
            &fpa,
            Some(&acc),
            None,
            None,
            "job-cash"
        )
        .err()
        .unwrap()
        .contains("job_to_cash.rs")
    );
}

#[test]
fn missing_tools_fail_before_creating_outputs() {
    let temp = temp::TempDir::new();
    let (close, fpa, _, _) = seed_all_tree(&temp.0);
    let out = temp.join("out");
    for tool in ["uv", "cargo"] {
        let stub = StubOps {
            missing_tool: Some(tool),
            handler: Box::new(|_, _, _, _| unreachable!()),
            seen: RefCell::new(Vec::new()),
        };
        assert!(
            prepare(&stub, &close, &out, &fpa, None, None, None, "quarter")
                .err()
                .unwrap()
                .contains(tool)
        );
    }
    assert!(!out.exists());
}

fn make_failing_stub(mode: &str) -> StubOps {
    let m = mode.to_owned();
    StubOps {
        missing_tool: None,
        seen: RefCell::new(Vec::new()),
        handler: Box::new(move |_, _, _, _| match m.as_str() {
            "timeout" => Err(CaptureError::Timeout {
                stdout: "partial".into(),
                stderr: "timed out".into(),
            }),
            "launch" => Err(CaptureError::Launch("unavailable".into())),
            _ => Ok(Captured {
                exit_code: Some(1),
                stdout: "partial".into(),
                stderr: "failure".into(),
            }),
        }),
    }
}

#[test]
fn failed_steps_preserve_diagnostics_and_never_write_manifest() {
    let temp = temp::TempDir::new();
    let (close, fpa, _, _) = seed_all_tree(&temp.0);
    let fake_ev = |_: &dyn Ops, _: &Path| Ok(Json::object([("revision", Json::str("fixture"))]));
    for mode in ["exit", "timeout", "launch"] {
        let out = temp.join(format!("results-{mode}"));
        let stub = make_failing_stub(mode);
        let err = run_workflows_with(
            &stub, &fake_ev, &close, &out, &fpa, None, None, None, "quarter", 30.0,
        )
        .unwrap_err();
        assert!(err.contains("failed"), "{err}");
        assert!(
            out.join("failed-calls.json").is_file()
                && out.join("replay.json").is_file()
                && !out.join("manifest.json").exists()
        );
        if mode == "exit" {
            let record = fs::read_to_string(out.join("failed-calls.json")).unwrap();
            assert_contract("failed_calls", &skeleton(&pyjson::loads(&record).unwrap()));
        }
    }
}

fn seed_all_tree(root: &Path) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let close = root.join("repo/packages/monthly-close-control-plane");
    let fpa = root.join("au-fpa-pack");
    let acc = root.join("australian-accounting");
    let wip = acc.join("packages/the-wip-tally");
    let grants = root.join("grants");
    fs::create_dir_all(&close).unwrap();
    fs::write(close.join("Cargo.toml"), "[package]\n").unwrap();
    for dir in [&fpa, &grants] {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("pyproject.toml"), "[project]\n").unwrap();
    }
    fs::create_dir_all(wip.join("examples")).unwrap();
    fs::write(wip.join("Cargo.toml"), "[package]\n").unwrap();
    fs::write(wip.join("examples/job_to_cash.rs"), "fn main() {}\n").unwrap();
    (close, fpa, acc, grants)
}

fn stub_version_reply(cmd: &[String]) -> Captured {
    let text = if cmd.iter().any(|s| s == "close-control") {
        "close-control 1.7.1\n"
    } else if cmd.iter().any(|s| s == "wip-tally") {
        "wip-tally 1.0.0\n"
    } else {
        "uv 0.13.9\n"
    };
    Captured {
        exit_code: Some(0),
        stdout: text.into(),
        stderr: String::new(),
    }
}

fn stub_compare_reply(cmd: &[String]) -> Captured {
    let cur = cmd
        .windows(2)
        .find(|w| w[0] == "--current-pack")
        .map(|w| PathBuf::from(&w[1]))
        .unwrap();
    let period = cur
        .parent()
        .unwrap()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let prev = if period == "2026-11-30" {
        "2026-10-31"
    } else {
        "2026-11-30"
    };
    let json = Json::object([
        ("previous_period", Json::str(prev)),
        ("current_period", Json::str(&period)),
        ("previous_status", Json::str("REVIEW")),
        ("current_status", Json::str("REVIEW")),
    ]);
    Captured {
        exit_code: Some(0),
        stdout: pyjson::pretty_ordered(&json),
        stderr: String::new(),
    }
}

fn handle_stub_command(cmd: &[String]) -> Result<Captured, CaptureError> {
    if cmd.last().map(String::as_str) == Some("--version") {
        return Ok(stub_version_reply(cmd));
    }
    if cmd.iter().any(|s| s == "-c") {
        return Ok(Captured {
            exit_code: Some(0),
            stdout: r#"{"python":"3.14","packages":[]}"#.into(),
            stderr: String::new(),
        });
    }
    let out_path = cmd
        .windows(2)
        .find(|w| w[0] == "--output")
        .map(|w| PathBuf::from(&w[1]));
    if cmd.iter().any(|s| s == "compare") {
        return Ok(stub_compare_reply(cmd));
    }
    if cmd.iter().any(|s| s == "review") {
        let target = out_path.unwrap();
        fs::create_dir_all(&target).unwrap();
        fs::write(
            target.join("close-review-pack.json"),
            r#"{"overall_status":"REVIEW","exceptions":[{}]}"#,
        )
        .unwrap();
        return Ok(Captured {
            exit_code: Some(2),
            stdout: String::new(),
            stderr: String::new(),
        });
    }
    respond_remaining_commands(cmd, out_path)
}

fn respond_remaining_commands(
    cmd: &[String],
    out_path: Option<PathBuf>,
) -> Result<Captured, CaptureError> {
    let joined = cmd.join(" ");
    if let Some(target) = out_path {
        return respond_output_command(&joined, &target);
    }
    respond_stdout_command(cmd, &joined)
}

fn respond_output_command(joined: &str, target: &Path) -> Result<Captured, CaptureError> {
    fs::create_dir_all(target).unwrap();
    if joined.contains("close_handoff.py") {
        fs::write(
            target.join("handoff.json"),
            r#"{"source_sha256":{"xero_bs.csv":"h","invoices.csv":"h","payments.csv":"h"}}"#,
        )
        .unwrap();
    } else if joined.contains("recurring.py") {
        fs::write(target.join("review.json"), r#"{"closed_through":"2026-10-31","actuals":{"ending_cash":"-1960"},"source_sha256":{"xero_bs.csv":"h","invoices.csv":"h","payments.csv":"h"}}"#).unwrap();
    } else if joined.contains("quarter.py") {
        let mut periods = Vec::new();
        for (c, cash) in utility_results::CUTOFFS
            .iter()
            .zip(utility_results::CASH.iter())
        {
            periods.push(Json::object([
                ("cutoff", Json::str(c)),
                ("balances", Json::object([("cash", Json::str(cash))])),
            ]));
            fs::create_dir_all(target.join(c)).unwrap();
        }
        fs::write(
            target.join("quarter.json"),
            pyjson::pretty_ordered(&Json::object([("periods", Json::Array(periods))])),
        )
        .unwrap();
    } else if joined.contains("grant-workpaper") {
        let findings: Vec<Json> = utility_results::GRANT_FINDINGS
            .iter()
            .map(|(c, r)| Json::object([("code", Json::str(c)), ("reference", Json::str(r))]))
            .collect();
        fs::write(
            target.join("workpaper.json"),
            pyjson::pretty_ordered(&Json::object([
                ("status", Json::str("REVIEW")),
                ("findings", Json::Array(findings)),
            ])),
        )
        .unwrap();
        return Ok(Captured {
            exit_code: Some(2),
            stdout: String::new(),
            stderr: String::new(),
        });
    }
    Ok(Captured {
        exit_code: Some(0),
        stdout: String::new(),
        stderr: String::new(),
    })
}

fn stub_project_cash(cmd: &[String]) -> Captured {
    let pack = cmd.windows(2).find(|w| w[0] == "--pack").unwrap()[1].clone();
    let cash = if pack.ends_with("job-base") {
        "-434500"
    } else {
        "-544500"
    };
    let weeks: Vec<Json> = (1..=13)
        .map(|i| {
            Json::object([
                ("week", Json::int(i)),
                (
                    "ending_cash",
                    Json::str(if i <= 4 {
                        "-140000"
                    } else if i <= 10 {
                        "5500"
                    } else {
                        cash
                    }),
                ),
            ])
        })
        .collect();
    Captured {
        exit_code: Some(0),
        stdout: pyjson::pretty_ordered(&Json::object([("weeks", Json::Array(weeks))])),
        stderr: String::new(),
    }
}

fn stub_grant_cash() -> Captured {
    let findings: Vec<Json> = utility_results::GRANT_FINDINGS
        .iter()
        .map(|(c, r)| Json::object([("code", Json::str(c)), ("reference", Json::str(r))]))
        .collect();
    let body = Json::object([
        ("workpaper_status", Json::str("REVIEW")),
        ("source_findings", Json::Array(findings)),
        (
            "forecast",
            Json::object([("closing_cash", Json::str("34800"))]),
        ),
        (
            "liquidity",
            Json::object([("status", Json::str("NO_SHORTFALL"))]),
        ),
        ("known_unpaid_allocations", Json::str("3200")),
        ("planned_commitment_cash", Json::str("200")),
        (
            "unplanned_commitments",
            Json::Array(vec![Json::object([
                ("allocation_id", Json::str("A4")),
                ("amount", Json::str("3000")),
            ])]),
        ),
    ]);
    Captured {
        exit_code: Some(0),
        stdout: pyjson::pretty_ordered(&body),
        stderr: String::new(),
    }
}

fn respond_stdout_command(cmd: &[String], joined: &str) -> Result<Captured, CaptureError> {
    if joined.contains("project_cash.py") {
        return Ok(stub_project_cash(cmd));
    }
    if joined.contains("grant_cash.py") {
        return Ok(stub_grant_cash());
    }
    Ok(Captured {
        exit_code: Some(0),
        stdout: String::new(),
        stderr: String::new(),
    })
}

#[test]
fn all_routes_validate_and_write_manifest() {
    let temp = temp::TempDir::new();
    let (close, fpa, acc, grants) = seed_all_tree(&temp.0);
    let output = temp.join("results");
    let env_root = temp.join("envs");
    let stub = StubOps {
        missing_tool: None,
        seen: RefCell::new(Vec::new()),
        handler: Box::new(|cmd, _, _, _| handle_stub_command(cmd)),
    };
    let stable =
        |_: &dyn Ops, _: &Path| Ok(Json::object([("revision", Json::str(&"a".repeat(40)))]));
    let (manifest, count) = run_workflows_with(
        &stub,
        &stable,
        &close,
        &output,
        &fpa,
        Some(&acc),
        Some(&grants),
        Some(&env_root),
        "all",
        300.0,
    )
    .unwrap();
    assert_eq!(count, 23);
    assert!(manifest.at("fixture_validation").is_str("passed"));
    assert_contract("manifest", &skeleton(&manifest));
    let Json::Array(calls) = manifest.at("calls") else {
        panic!("calls must be an array");
    };
    let sequence = calls
        .iter()
        .map(|call| {
            Json::Array(vec![
                call.at("owner").clone(),
                call.at("kind").clone(),
                call.at("expected_exit").clone(),
            ])
        })
        .collect();
    assert_contract("calls", &Json::Array(sequence));
    assert!(output.join("manifest.json").is_file() && !output.join("failed-results.json").exists());
}

#[test]
fn source_mutation_during_run_is_refused() {
    let temp = temp::TempDir::new();
    let (close, fpa, acc, grants) = seed_all_tree(&temp.0);
    let stub = StubOps {
        missing_tool: None,
        seen: RefCell::new(Vec::new()),
        handler: Box::new(|cmd, _, _, _| handle_stub_command(cmd)),
    };
    let mutate_calls = RefCell::new(0usize);
    let mutated = |_: &dyn Ops, _: &Path| {
        let mut n = mutate_calls.borrow_mut();
        *n += 1;
        let rev = if *n <= 4 {
            "a".repeat(40)
        } else {
            "b".repeat(40)
        };
        Ok(Json::object([("revision", Json::str(&rev))]))
    };
    let mut_out = temp.join("mutated-results");
    let err = run_workflows_with(
        &stub,
        &mutated,
        &close,
        &mut_out,
        &fpa,
        Some(&acc),
        Some(&grants),
        None,
        "all",
        300.0,
    )
    .unwrap_err();
    assert!(err.contains("Source changed"), "{err}");
    assert!(
        mut_out.join("source-changes.json").is_file() && !mut_out.join("manifest.json").exists()
    );
}

fn run_cli_case(root: &Path, args: &[&str]) -> (i32, String, String) {
    let vec_args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run_main(
        &sys_ops(),
        root,
        "utility_workflows",
        &vec_args,
        &mut out,
        &mut err,
    );
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

/// The cases and contracts tests/test_utility_workflows.py records from
/// utility_workflows.py.
fn recorded() -> Json {
    pyjson::loads(include_str!("../fixtures/utility_workflows_cli.json")).unwrap()
}

fn text(value: &Json) -> String {
    match value {
        Json::Str(s) => s.to_utf8().unwrap(),
        other => panic!("expected a string, got {other:?}"),
    }
}

/// `_skeleton` in the Python test: keys and Python type names, lists by
/// their first item, stub-shaped sections as `*`.
fn skeleton(value: &Json) -> Json {
    match value {
        Json::Object(items) => Json::Object(
            items
                .iter()
                .map(|(key, item)| {
                    let stubbed = ["projects", "runtimes", "outputs_sha256"]
                        .iter()
                        .any(|k| key.is(k));
                    (
                        key.clone(),
                        if stubbed {
                            Json::str("*")
                        } else {
                            skeleton(item)
                        },
                    )
                })
                .collect(),
        ),
        Json::Array(items) => Json::Array(items.iter().take(1).map(skeleton).collect()),
        Json::Str(_) => Json::str("str"),
        Json::Int(_) => Json::str("int"),
        Json::Float(_) => Json::str("float"),
        Json::Bool(_) => Json::str("bool"),
        Json::Null => Json::str("NoneType"),
    }
}

fn assert_contract(name: &str, actual: &Json) {
    let expected = recorded();
    let expected = expected.at("contracts").at(name);
    assert!(
        pyjson::py_eq(expected, actual, false),
        "{name}: {actual:?} != {expected:?}"
    );
}

#[test]
fn recorded_python_cases_match() {
    let fixture = recorded();
    let Json::Array(cases) = fixture.at("cases") else {
        panic!("cases must be an array");
    };
    assert!(cases.len() >= 10);
    let prog = text(fixture.at("prog"));
    for case in cases {
        let name = text(case.at("name"));
        let temp = temp::TempDir::new();
        let root = pypath::text(&temp.0).replace('\\', "/");
        let close = temp.join("pipeline/packages/monthly-close-control-plane");
        fs::create_dir_all(&close).unwrap();
        fs::write(close.join("Cargo.toml"), "[package]").unwrap();
        fs::create_dir_all(temp.join("fpa")).unwrap();
        fs::write(temp.join("fpa/pyproject.toml"), "[project]").unwrap();
        fs::create_dir(temp.join("existing")).unwrap();
        let Json::Array(raw) = case.at("args") else {
            panic!("{name}: args must be an array");
        };
        let args: Vec<String> = raw
            .iter()
            .map(|a| text(a).replace("{root}", &root))
            .collect();
        let stub = StubOps {
            missing_tool: None,
            seen: RefCell::new(Vec::new()),
            handler: Box::new(|cmd, _, _, _| panic!("no command runs here: {cmd:?}")),
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run_main(&stub, &close, &prog, &args, &mut out, &mut err);
        let Json::Int(exit) = case.at("exit") else {
            panic!("{name}: exit must be an integer");
        };
        assert_eq!(code.to_string(), exit.to_string(), "{name}: exit code");
        // write_stream translates newlines as Python's text mode does on
        // Windows; the recorded cases hold the untranslated text.
        let lines = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap().replace("\r\n", "\n");
        assert_eq!(lines(out), text(case.at("stdout")), "{name}: stdout");
        assert_eq!(lines(err), text(case.at("stderr")), "{name}: stderr");
    }
}

#[test]
fn cli_help_errors_and_invalid_timeout_keep_contracts() {
    let temp = temp::TempDir::new();
    let (code, out, err) = run_cli_case(&temp.0, &["--help"]);
    assert!(code == 0 && out.contains("--workflow") && err.is_empty());
    let (code, _, err) = run_cli_case(&temp.0, &["--fpa", "x"]);
    assert!(code == 2 && err.contains("--output"));
    let bad_out = temp.join("results");
    let fpa_s = temp.0.to_string_lossy().into_owned();
    let out_s = bad_out.to_string_lossy().into_owned();
    let (code, _, err) = run_cli_case(
        &temp.0,
        &["--fpa", &fpa_s, "--output", &out_s, "--timeout", "0"],
    );
    assert_eq!(code, 1);
    assert_eq!(
        err.replace("\r\n", "\n"),
        "Utility workflows: Command timeout must be positive and at most 3600 seconds\n"
    );
    assert!(!bad_out.exists());
}

#[test]
fn toml_parser_handles_multiline_strings_and_inline_workspace() {
    let toml = concat!(
        "[package]\n",
        "description = \"\"\"\n[tool.uv.workspace]\nmembers = [\"bogus\"]\n\"\"\"\n",
        "note = '''\n[ignored]\nquoted \"\"\"stays\"\"\" literal\n'''\n",
        "[tool.uv]\n",
        "workspace = { extra = { nested = \"}\" }, members = [\"packages/*\"], exclude = [\"packages/ignored\"] }\n",
    );
    let spec = parse_uv_workspace(toml);
    assert!(spec.defined);
    assert_eq!(spec.members, vec!["packages/*".to_owned()]);
    assert_eq!(spec.exclude, vec!["packages/ignored".to_owned()]);
    let sample = "\"\"\"\nhello \\\n  \"world\"\"\"\"\"";
    let (parsed, end) = parse_toml_string(sample, 0).unwrap();
    assert_eq!(parsed, "hello \"world\"\"");
    assert_eq!(end, sample.len());
}

#[test]
fn strip_toml_comments_handles_four_and_five_quote_closing_delimiters() {
    assert_eq!(
        strip_toml_comments("\"\"\"x\"\"\"\" # comment\n'''y''''' # comment"),
        "\"\"\"x\"\"\"\" \n'''y''''' "
    );
    assert_eq!(
        strip_toml_comments(
            "a = \"\"\"x # kept\"\"\"\" # stripped\nb = '''y # kept''''' # stripped\nc = \"z\" # stripped"
        ),
        "a = \"\"\"x # kept\"\"\"\" \nb = '''y # kept''''' \nc = \"z\" "
    );
    let toml = concat!(
        "a = \"\"\"x\"\"\"\" # comment\n",
        "b = '''y''''' # comment\n",
        "[tool.uv.workspace] # real\n",
        "members = [\"packages/*\"] # keep\n",
    );
    let spec = parse_uv_workspace(toml);
    assert!(spec.defined);
    assert_eq!(spec.members, vec!["packages/*".to_owned()]);
}

#[test]
fn py_path_match_matches_purepath_brackets_anchors_and_case() {
    assert!(py_path_match_ci("a/b/c", "**", false));
    assert!(py_path_match_ci("a/b/c", "a/**/c", false));
    assert!(!py_path_match_ci("packages/x/y", "packages/**", false));
    assert!(py_path_match_ci("packages/a1", "packages/a[0-9]", false));
    assert!(!py_path_match_ci("packages/a1", "packages/a[!0-9]", false));
    assert!(py_path_match_ci("a*b", "a[*]b", false));
    assert!(py_path_match_ci("a^", "a[^b]", false));
    assert!(py_path_match_ci("a[", "a[", false));
    assert!(!py_path_match_ci("packages/a", "/packages/a", false));
    assert!(py_path_match_ci("/packages/a", "/packages/a", false));
    assert!(!py_path_match_ci("/x/packages/a", "/packages/a", false));
    assert!(py_path_match_ci("Packages/Foo", "packages/foo", true));
    assert!(!py_path_match_ci("Packages/Foo", "packages/foo", false));
}

#[cfg(unix)]
fn write_exec_shim(bin: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let p = bin.join("fake-wf-tool");
    fs::write(&p, "#!/bin/sh\necho \"$1\"\n").unwrap();
    let mut perms = fs::metadata(&p).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&p, perms).unwrap();
    p
}

#[cfg(not(unix))]
fn write_exec_shim(bin: &Path) -> PathBuf {
    let p = bin.join("fake-wf-tool.cmd");
    fs::write(&p, "@echo off\r\necho %1\r\n").unwrap();
    p
}

#[test]
fn captured_resolves_path_shim_and_reports_signal_exit() {
    let temp = temp::TempDir::new();
    let bin = temp.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let shim = write_exec_shim(&bin);
    let path_val = pypath::text(&bin);
    let found = which_on_path_in("fake-wf-tool", Some(OsStr::new(&path_val))).unwrap();
    if cfg!(windows) {
        let (got, exp) = (pypath::text(&found), pypath::text(&shim));
        assert!(got.eq_ignore_ascii_case(&exp));
    } else {
        assert_eq!(found, shim);
    }
    let env_vars = vec![("PATH".to_owned(), path_val)];
    let cap = captured(
        &["fake-wf-tool".into(), "ok".into()],
        &temp.0,
        &env_vars,
        10.0,
    )
    .unwrap();
    assert_eq!((cap.exit_code, cap.stdout.trim()), (Some(0), "ok"));
    #[cfg(unix)]
    {
        let sig = captured(
            &["sh".into(), "-c".into(), "kill -9 $$".into()],
            &temp.0,
            &[],
            10.0,
        )
        .unwrap();
        assert_eq!(sig.exit_code, Some(-9));
    }
}
