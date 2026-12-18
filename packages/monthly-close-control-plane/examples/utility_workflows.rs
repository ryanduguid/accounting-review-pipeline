// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Run fabricated workflows with explicit lock authority and source evidence.

#[path = "support/pyprocess.rs"]
mod pyprocess;
#[path = "support/pyusage.rs"]
mod pyusage;
#[cfg(test)]
#[path = "../tests/support/temp.rs"]
pub(crate) mod temp;
#[path = "support/utility_cli.rs"]
mod utility_cli;
#[path = "support/utility_prepare.rs"]
mod utility_prepare;
#[path = "support/utility_provenance.rs"]
mod utility_provenance;
#[path = "utility_results.rs"]
mod utility_results;
#[path = "support/uv_workspace.rs"]
mod uv_workspace;

use monthly_close_control_plane::{
    pyjson::{self, Json, PyStr},
    pypath, sha256,
};
#[cfg(test)]
use pyprocess::which_on_path_in;
#[cfg(test)]
use std::ffi::OsStr;
use std::{
    collections::BTreeMap,
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    time::Instant,
};
use utility_cli::{HELP, parse_cli, usage_line};
use utility_prepare::{native_wip, prepare};
use utility_provenance::{CaptureError, Ops, SystemOps, project_evidence};
#[cfg(test)]
use utility_provenance::{Captured, captured, git_output};
use utility_results::CallRecord;
use uv_workspace::posix_rel;
#[cfg(test)]
use uv_workspace::{parse_toml_string, parse_uv_workspace, py_path_match_ci, strip_toml_comments};

const WIP_BIN: &[&str] = &[
    "cargo",
    "run",
    "--locked",
    "--quiet",
    "--bin",
    "wip-tally",
    "--",
];
const WIP_EXAMPLE: &[&str] = &[
    "cargo",
    "run",
    "--locked",
    "--quiet",
    "--example",
    "job_to_cash",
    "--",
];
const CLOSE_BIN: &[&str] = &[
    "cargo",
    "run",
    "--locked",
    "--release",
    "--quiet",
    "--bin",
    "close-control",
    "--",
];
const GRANTS_BIN: &[&str] = &[
    "cargo",
    "run",
    "--locked",
    "--release",
    "--quiet",
    "--bin",
    "grant-workpaper",
    "--",
];
const PYTHON_PROBE: &str = "import sys,json,importlib.metadata as m; print(json.dumps({'python':sys.version,'packages':sorted((d.metadata['Name'],d.version) for d in m.distributions())}))";

struct WorkflowContext<'a> {
    ops: &'a dyn Ops,
    component: &'a Path,
    projects: &'a [(&'static str, PathBuf)],
    provenance: &'a Json,
    project_revs: &'a BTreeMap<String, Option<String>>,
    output: &'a Path,
    environment_root: Option<&'a Path>,
    timeout: f64,
    calls: Vec<CallRecord>,
}

enum RunFailure {
    CallRecorded(String),
    SourceChanged(String),
    Other(String),
}

fn call_to_json(call: &CallRecord) -> Json {
    Json::object([
        ("owner", Json::str(&call.owner)),
        ("kind", Json::str(&call.kind)),
        (
            "arguments",
            Json::Array(call.arguments.iter().map(|s| Json::str(s)).collect()),
        ),
        (
            "exit_code",
            call.exit_code
                .map_or(Json::Null, |c| Json::int(i64::from(c))),
        ),
        ("expected_exit", Json::int(i64::from(call.expected_exit))),
        ("elapsed_seconds", Json::Float(call.elapsed_seconds)),
        (
            "failure",
            call.failure.as_deref().map_or(Json::Null, Json::str),
        ),
    ])
}

fn calls_to_json(calls: &[CallRecord]) -> Json {
    Json::Array(calls.iter().map(call_to_json).collect())
}

fn project_revisions(provenance: &Json) -> BTreeMap<String, Option<String>> {
    let mut map = BTreeMap::new();
    if let Some(pairs) = provenance.as_object() {
        for (owner, evidence) in pairs {
            if let Some(name) = owner.to_utf8() {
                let rev = evidence
                    .get("revision")
                    .and_then(Json::as_pystr)
                    .and_then(|s| s.to_utf8());
                map.insert(name, rev);
            }
        }
    }
    map
}

impl<'a> WorkflowContext<'a> {
    fn project(&self, owner: &str) -> &Path {
        &self
            .projects
            .iter()
            .find(|(o, _)| *o == owner)
            .expect("known owner")
            .1
    }

    fn execute(
        &mut self,
        owner: &str,
        arguments: &[&str],
        expected: i32,
        kind: &str,
        runner_override: Option<&[&str]>,
    ) -> Result<String, RunFailure> {
        let project = self.project(owner).to_path_buf();
        let project_str = pypath::text(&project);
        let mut command: Vec<String> = match runner_override {
            Some(runner) => runner.iter().map(|s| (*s).to_owned()).collect(),
            None if owner == "close" => CLOSE_BIN.iter().map(|s| (*s).to_owned()).collect(),
            None => [
                "uv",
                "run",
                "--project",
                &project_str,
                "--locked",
                "--python",
                "3.14",
                "python",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        };
        command.extend(arguments.iter().map(|s| (*s).to_owned()));
        let env_vars = match self.environment_root {
            Some(root) => vec![(
                "UV_PROJECT_ENVIRONMENT".to_owned(),
                pypath::text(&root.join(owner)),
            )],
            None => Vec::new(),
        };
        self.record_execution(
            owner, &project, &command, arguments, expected, kind, &env_vars,
        )
    }

    fn write_failed_call_report(&self, stdout: &str, stderr: &str) {
        let record = Json::object([
            ("calls", calls_to_json(&self.calls)),
            ("projects", self.provenance.clone()),
            ("stdout", Json::str(stdout)),
            ("stderr", Json::str(stderr)),
        ]);
        let _ = utility_results::write_platform_text(
            &self.output.join("failed-calls.json"),
            &pyjson::pretty_ordered(&record),
        );
    }

    fn record_failed_call(
        &self,
        owner: &str,
        reason: &str,
        stdout: &str,
        stderr: &str,
    ) -> RunFailure {
        self.write_failed_call_report(stdout, stderr);
        let msg = format!(
            "{owner} command {}: {reason}; see failed-calls.json",
            self.calls.len()
        );
        let _ = utility_results::summary(
            self.output,
            &self.calls,
            self.project_revs,
            None,
            Some(&msg),
        );
        RunFailure::CallRecorded(format!(
            "{owner} failed ({reason}); see {}",
            pypath::text(&self.output.join("failed-calls.json"))
        ))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "records one subprocess invocation and failure artefact"
    )]
    fn record_execution(
        &mut self,
        owner: &str,
        cwd: &Path,
        command: &[String],
        arguments: &[&str],
        expected: i32,
        kind: &str,
        env_vars: &[(String, String)],
    ) -> Result<String, RunFailure> {
        let started = Instant::now();
        let (exit_code, stdout, stderr, failure) =
            match self.ops.run(command, cwd, env_vars, self.timeout) {
                Ok(cap) => (cap.exit_code, cap.stdout, cap.stderr, None),
                Err(CaptureError::Timeout { stdout, stderr }) => (
                    None,
                    stdout,
                    stderr,
                    Some("timeout_or_interrupt".to_owned()),
                ),
                Err(CaptureError::Launch(msg)) => {
                    (None, String::new(), msg, Some("launch_error".to_owned()))
                }
            };
        let elapsed = (started.elapsed().as_secs_f64() * 1_000_000.0).round() / 1_000_000.0;
        self.calls.push(CallRecord {
            owner: owner.to_owned(),
            kind: kind.to_owned(),
            arguments: arguments.iter().map(|s| (*s).to_owned()).collect(),
            exit_code,
            expected_exit: expected,
            elapsed_seconds: elapsed,
            failure: failure.clone(),
        });
        if failure.is_some() || exit_code != Some(expected) {
            let reason = failure
                .unwrap_or_else(|| exit_code.map_or_else(|| "None".to_owned(), |c| c.to_string()));
            return Err(self.record_failed_call(owner, &reason, &stdout, &stderr));
        }
        Ok(stdout)
    }

    fn close_pack(
        &mut self,
        current: &Path,
        prior: &Path,
        subledger: &Path,
        target: &Path,
        mapping: Option<&Path>,
    ) -> Result<(), RunFailure> {
        let (c, p, s, t) = (
            pypath::text(current),
            pypath::text(prior),
            pypath::text(subledger),
            pypath::text(target),
        );
        let mut args: Vec<String> = vec![
            "review".into(),
            "--current".into(),
            c,
            "--prior".into(),
            p,
            "--subledger".into(),
            s,
            "--output".into(),
            t.clone(),
        ];
        if let Some(map_path) = mapping {
            args.push("--mapping".into());
            args.push(pypath::text(map_path));
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        self.execute("close", &refs, 2, "workflow", None)?;
        self.execute("close", &["view", "--pack-dir", &t], 0, "workflow", None)?;
        Ok(())
    }
}

fn is_ascii_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn check_semver_line(text: &str, prefix: &str) -> Option<String> {
    let rest = text.strip_prefix(prefix)?;
    let version = rest
        .strip_suffix("\r\n")
        .or_else(|| rest.strip_suffix('\n'))?;
    let mut parts = version.split('.');
    let (major, minor, patch) = (parts.next()?, parts.next()?, parts.next()?);
    let valid_major =
        major.starts_with(|c: char| ('1'..='9').contains(&c)) && is_ascii_digits(major);
    if parts.next().is_some() || !valid_major || !is_ascii_digits(minor) || !is_ascii_digits(patch)
    {
        return None;
    }
    Some(version.to_owned())
}

fn probe_rust_runtime(
    ctx: &mut WorkflowContext<'_>,
    owner: &str,
    command: &str,
    runner: Option<&[&str]>,
    error: &str,
) -> Result<Json, RunFailure> {
    let out = ctx.execute(owner, &["--version"], 0, "runtime", runner)?;
    let ver = check_semver_line(&out, &format!("{command} "))
        .ok_or_else(|| RunFailure::Other(error.to_owned()))?;
    Ok(Json::object([
        ("runtime", Json::str("rust")),
        ("command", Json::str(command)),
        ("version", Json::str(&ver)),
    ]))
}

fn collect_runtimes(ctx: &mut WorkflowContext<'_>) -> Result<(Json, String), RunFailure> {
    let mut pairs = Vec::new();
    let owners: Vec<&'static str> = ctx.projects.iter().map(|(o, _)| *o).collect();
    for owner in owners {
        let entry = if owner == "close" {
            probe_rust_runtime(
                ctx,
                owner,
                "close-control",
                None,
                "Native close runtime version differs",
            )?
        } else if owner == "wip" && native_wip(ctx.project(owner)) {
            probe_rust_runtime(
                ctx,
                owner,
                "wip-tally",
                Some(WIP_BIN),
                "Native WIP runtime version differs",
            )?
        } else {
            let out = ctx.execute(owner, &["-c", PYTHON_PROBE], 0, "runtime", None)?;
            pyjson::loads(&out).map_err(|_| RunFailure::Other("Invalid runtime JSON".to_owned()))?
        };
        pairs.push((PyStr::from(owner), entry));
    }
    let uv = ctx
        .ops
        .run(
            &["uv".to_owned(), "--version".to_owned()],
            ctx.component,
            &[],
            30.0,
        )
        .ok()
        .filter(|c| c.exit_code == Some(0))
        .ok_or_else(|| RunFailure::Other("Unable to record uv version".to_owned()))?;
    Ok((Json::Object(pairs), uv.stdout.trim().to_owned()))
}

fn verify_close_forecast_sources(inputs: &Path, refresh: &Path) -> Result<(), RunFailure> {
    let handoff = utility_results::read_json(inputs, "handoff.json")
        .map_err(|e| RunFailure::Other(e.to_string()))?;
    let refreshed = utility_results::read_json(refresh, "review.json")
        .map_err(|e| RunFailure::Other(e.to_string()))?;
    let h_sha = handoff
        .get("source_sha256")
        .ok_or_else(|| RunFailure::Other("Missing source_sha256".into()))?;
    let r_sha = refreshed
        .get("source_sha256")
        .ok_or_else(|| RunFailure::Other("Missing source_sha256".into()))?;
    for name in ["xero_bs.csv", "invoices.csv", "payments.csv"] {
        let a = h_sha
            .get(name)
            .ok_or_else(|| RunFailure::Other(format!("Missing {name}")))?;
        let b = r_sha
            .get(name)
            .ok_or_else(|| RunFailure::Other(format!("Missing {name}")))?;
        if !pyjson::py_eq(a, b, false) {
            return Err(RunFailure::Other(
                "Close and forecast sources differ".to_owned(),
            ));
        }
    }
    Ok(())
}

fn run_close_forecast(ctx: &mut WorkflowContext<'_>) -> Result<(), RunFailure> {
    let inputs = ctx.output.join("lumbridge-inputs");
    let pack = ctx.output.join("lumbridge-close");
    let refresh = ctx.output.join("lumbridge-refresh");
    let in_s = pypath::text(&inputs);
    let ref_s = pypath::text(&refresh);
    ctx.execute(
        "fpa",
        &[
            "examples/lumbridge-services/models/generated/close_handoff.py",
            "--output",
            &in_s,
        ],
        0,
        "workflow",
        None,
    )?;
    ctx.close_pack(
        &inputs.join("current.csv"),
        &inputs.join("prior.csv"),
        &inputs.join("subledger.csv"),
        &pack,
        Some(&inputs.join("mapping.csv")),
    )?;
    ctx.execute(
        "fpa",
        &[
            "examples/lumbridge-services/models/generated/recurring.py",
            "--output",
            &ref_s,
        ],
        0,
        "workflow",
        None,
    )?;
    verify_close_forecast_sources(&inputs, &refresh)
}

fn compare_quarter_periods(
    ctx: &mut WorkflowContext<'_>,
    prior: &Path,
    current: &Path,
) -> Result<(), RunFailure> {
    let (pp, cp) = (
        pypath::text(&prior.join("close")),
        pypath::text(&current.join("close")),
    );
    let (pt, ct) = (
        pypath::text(&prior.join("trial-balance.csv")),
        pypath::text(&current.join("trial-balance.csv")),
    );
    let args = [
        "compare",
        "--previous-pack",
        &pp,
        "--current-pack",
        &cp,
        "--previous-tb",
        &pt,
        "--current-tb",
        &ct,
    ];
    let cmp = ctx.execute("close", &args, 0, "workflow", None)?;
    utility_results::write_platform_text(&current.join("comparison.json"), &cmp)
        .map_err(|e| RunFailure::Other(e.to_string()))
}

fn run_quarter(ctx: &mut WorkflowContext<'_>) -> Result<(), RunFailure> {
    let quarter = ctx.output.join("quarter");
    let q_str = pypath::text(&quarter);
    ctx.execute(
        "fpa",
        &["examples/quarter-close/quarter.py", "--output", &q_str],
        0,
        "workflow",
        None,
    )?;
    let q_doc = utility_results::read_json(&quarter, "quarter.json")
        .map_err(|e| RunFailure::Other(e.to_string()))?;
    let periods = q_doc
        .get("periods")
        .ok_or_else(|| RunFailure::Other("Missing periods".into()))?;
    utility_results::quarter_periods(periods).map_err(|e| RunFailure::Other(e.to_string()))?;
    let cutoffs: Vec<String> = periods
        .as_array()
        .expect("checked")
        .iter()
        .map(|p| p.at("cutoff").as_pystr().unwrap().to_utf8().unwrap())
        .collect();
    for index in 1..cutoffs.len() {
        let current = quarter.join(&cutoffs[index]);
        let prior = quarter.join(&cutoffs[index - 1]);
        ctx.close_pack(
            &current.join("trial-balance.csv"),
            &prior.join("trial-balance.csv"),
            &current.join("subledger.csv"),
            &current.join("close"),
            None,
        )?;
        if index > 1 {
            compare_quarter_periods(ctx, &prior, &current)?;
        }
    }
    Ok(())
}

fn run_job_cash(ctx: &mut WorkflowContext<'_>) -> Result<(), RunFailure> {
    let wip_native = native_wip(ctx.project("wip"));
    for (label, extra) in [("job-base", "0"), ("job-extra-cost", "100000")] {
        let target = ctx.output.join(label);
        let t_str = pypath::text(&target);
        if wip_native {
            ctx.execute(
                "wip",
                &["--output", &t_str, "--extra-cost-to-complete", extra],
                0,
                "workflow",
                Some(WIP_EXAMPLE),
            )?;
        } else {
            ctx.execute(
                "wip",
                &[
                    "examples/job_to_cash.py",
                    "--output",
                    &t_str,
                    "--extra-cost-to-complete",
                    extra,
                ],
                0,
                "workflow",
                None,
            )?;
        }
        let forecast = ctx.execute(
            "fpa",
            &["examples/job-to-cash/project_cash.py", "--pack", &t_str],
            0,
            "workflow",
            None,
        )?;
        utility_results::write_platform_text(&target.join("project-cash.json"), &forecast)
            .map_err(|e| RunFailure::Other(e.to_string()))?;
    }
    Ok(())
}

fn run_grant_cash(ctx: &mut WorkflowContext<'_>) -> Result<(), RunFailure> {
    let grant = ctx.output.join("grants");
    let g_str = pypath::text(&grant);
    ctx.execute(
        "grants",
        &["--input", "examples/two-grants", "--output", &g_str],
        2,
        "workflow",
        Some(GRANTS_BIN),
    )?;
    let workpaper = grant.join("workpaper.json");
    let bytes = fs::read(&workpaper).map_err(|e| RunFailure::Other(e.to_string()))?;
    let digest = sha256(&bytes);
    let w_str = pypath::text(&workpaper);
    let out = ctx.execute(
        "fpa",
        &[
            "examples/restricted-cash/grant_cash.py",
            "--workpaper",
            &w_str,
            "--workpaper-sha256",
            &digest,
        ],
        0,
        "workflow",
        None,
    )?;
    utility_results::write_platform_text(&ctx.output.join("grant-cash.json"), &out)
        .map_err(|e| RunFailure::Other(e.to_string()))
}

fn collect_output_hashes(output: &Path) -> Result<Vec<(PyStr, Json)>, String> {
    fn walk(dir: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                walk(&path, files)?;
            } else if entry.file_type()?.is_file() {
                files.push(path);
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(output, &mut files).map_err(|e| e.to_string())?;
    let mut pairs: Vec<(String, String)> = files
        .into_iter()
        .map(|p| {
            let rel = posix_rel(p.strip_prefix(output).expect("within output"));
            let digest = sha256(&fs::read(&p).map_err(|e| e.to_string())?);
            Ok((rel, digest))
        })
        .collect::<Result<_, String>>()?;
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(pairs
        .into_iter()
        .map(|(k, v)| (PyStr::from(k.as_str()), Json::str(&v)))
        .collect())
}

fn run_selected_routes(ctx: &mut WorkflowContext<'_>, workflow: &str) -> Result<(), RunFailure> {
    if matches!(workflow, "all" | "close-forecast") {
        run_close_forecast(ctx)?;
    }
    if matches!(workflow, "all" | "quarter") {
        run_quarter(ctx)?;
    }
    if matches!(workflow, "all" | "job-cash") {
        run_job_cash(ctx)?;
    }
    if matches!(workflow, "all" | "grant-cash") {
        run_grant_cash(ctx)?;
    }
    Ok(())
}

fn verify_sources_unchanged(
    ctx: &WorkflowContext<'_>,
    evidence_fn: &dyn Fn(&dyn Ops, &Path) -> Result<Json, String>,
) -> Result<(), RunFailure> {
    let after_pairs = ctx
        .projects
        .iter()
        .map(|&(owner, ref proj)| evidence_fn(ctx.ops, proj).map(|ev| (PyStr::from(owner), ev)))
        .collect::<Result<Vec<_>, String>>()
        .map_err(RunFailure::Other)?;
    let after = Json::Object(after_pairs);
    if !pyjson::py_eq(&after, ctx.provenance, false) {
        let change = Json::object([("before", ctx.provenance.clone()), ("after", after)]);
        let _ = utility_results::write_platform_text(
            &ctx.output.join("source-changes.json"),
            &pyjson::pretty_ordered(&change),
        );
        let _ = utility_results::summary(
            ctx.output,
            &ctx.calls,
            ctx.project_revs,
            None,
            Some("Source changed during execution; see source-changes.json"),
        );
        return Err(RunFailure::SourceChanged(
            "Source changed during the run; review source-changes.json".to_owned(),
        ));
    }
    Ok(())
}

fn execute_and_finalise(
    ctx: &mut WorkflowContext<'_>,
    workflow: &str,
    evidence_fn: &dyn Fn(&dyn Ops, &Path) -> Result<Json, String>,
) -> Result<Json, RunFailure> {
    let (runtimes, uv_ver) = collect_runtimes(ctx)?;
    run_selected_routes(ctx, workflow)?;
    let verified = utility_results::validate(ctx.output, workflow, &ctx.calls, ctx.project_revs)
        .map_err(|e| RunFailure::Other(e.to_string()))?;
    verify_sources_unchanged(ctx, evidence_fn)?;
    utility_results::summary(
        ctx.output,
        &ctx.calls,
        ctx.project_revs,
        Some(&verified),
        None,
    )
    .map_err(|e| RunFailure::Other(e.to_string()))?;
    let output_hashes = collect_output_hashes(ctx.output).map_err(RunFailure::Other)?;
    let manifest = build_manifest(workflow, ctx, runtimes, &uv_ver, output_hashes);
    let tmp = ctx.output.join("manifest.json.tmp");
    utility_results::write_platform_text(&tmp, &pyjson::pretty_ordered(&manifest))
        .map_err(|e| RunFailure::Other(e.to_string()))?;
    fs::rename(&tmp, ctx.output.join("manifest.json"))
        .map_err(|e| RunFailure::Other(e.to_string()))?;
    Ok(manifest)
}

fn build_manifest(
    workflow: &str,
    ctx: &WorkflowContext<'_>,
    runtimes: Json,
    uv_ver: &str,
    output_hashes: Vec<(PyStr, Json)>,
) -> Json {
    Json::object([
        ("fixture_validation", Json::str("passed")),
        ("execution_mode", Json::str("source-project")),
        ("schema_version", Json::str("utility-workflows.v2")),
        ("workflow", Json::str(workflow)),
        ("calls", calls_to_json(&ctx.calls)),
        ("projects", ctx.provenance.clone()),
        ("runtimes", runtimes),
        (
            "tools",
            Json::object([
                (
                    "driver",
                    Json::str(concat!(
                        "utility_workflows (Rust), monthly-close-control-plane ",
                        env!("CARGO_PKG_VERSION")
                    )),
                ),
                ("uv", Json::str(uv_ver)),
            ]),
        ),
        ("outputs_sha256", Json::Object(output_hashes)),
        (
            "scope",
            Json::str(
                "Fabricated local workflows. Engine review statuses remain unchanged. Fresh environments do not establish a hosted CI result.",
            ),
        ),
    ])
}

fn write_replay_record(output: &Path, workflow: &str, provenance: &Json) -> Result<(), String> {
    fs::create_dir_all(output).map_err(|e| e.to_string())?;
    let replay = Json::object([
        ("schema_version", Json::str("utility-workflows.v2")),
        ("workflow", Json::str(workflow)),
        ("projects", provenance.clone()),
    ]);
    utility_results::write_platform_text(
        &output.join("replay.json"),
        &pyjson::pretty_ordered(&replay),
    )
    .map_err(|e| e.to_string())
}

#[expect(
    clippy::too_many_arguments,
    reason = "CLI configuration for run_workflows"
)]
fn run_workflows_with(
    ops: &dyn Ops,
    evidence_fn: &dyn Fn(&dyn Ops, &Path) -> Result<Json, String>,
    component: &Path,
    output: &Path,
    fpa: &Path,
    accounting: Option<&Path>,
    grants: Option<&Path>,
    environment_root: Option<&Path>,
    workflow: &str,
    timeout: f64,
) -> Result<(Json, usize), String> {
    if !(timeout > 0.0 && timeout <= 3600.0) {
        return Err("Command timeout must be positive and at most 3600 seconds".to_owned());
    }
    let prepared = prepare(
        ops,
        component,
        output,
        fpa,
        accounting,
        grants,
        environment_root,
        workflow,
    )?;
    let prov_pairs = prepared
        .projects
        .iter()
        .map(|&(owner, ref proj)| evidence_fn(ops, proj).map(|ev| (PyStr::from(owner), ev)))
        .collect::<Result<Vec<_>, String>>()?;
    let provenance = Json::Object(prov_pairs);
    let project_revs = project_revisions(&provenance);
    write_replay_record(&prepared.output, workflow, &provenance)?;
    if let Some(env_root) = &prepared.environment_root {
        fs::create_dir_all(env_root).map_err(|e| e.to_string())?;
    }
    let mut ctx = WorkflowContext {
        ops,
        component,
        projects: &prepared.projects,
        provenance: &provenance,
        project_revs: &project_revs,
        output: &prepared.output,
        environment_root: prepared.environment_root.as_deref(),
        timeout,
        calls: Vec::new(),
    };
    finish_workflow(&mut ctx, workflow, evidence_fn)
}

fn record_validation_failure(ctx: &WorkflowContext<'_>, msg: &str) -> String {
    if ctx.output.join("failed-calls.json").exists()
        || ctx.output.join("source-changes.json").exists()
    {
        return msg.to_owned();
    }
    let notice = "Fixture result validation failed; see failed-results.json";
    let _ = utility_results::summary(ctx.output, &ctx.calls, ctx.project_revs, None, Some(notice));
    let record = Json::object([
        ("error", Json::str(msg)),
        ("calls", calls_to_json(&ctx.calls)),
        ("projects", ctx.provenance.clone()),
    ]);
    let _ = utility_results::write_platform_text(
        &ctx.output.join("failed-results.json"),
        &pyjson::pretty_ordered(&record),
    );
    notice.to_owned()
}

fn finish_workflow(
    ctx: &mut WorkflowContext<'_>,
    workflow: &str,
    evidence_fn: &dyn Fn(&dyn Ops, &Path) -> Result<Json, String>,
) -> Result<(Json, usize), String> {
    match execute_and_finalise(ctx, workflow, evidence_fn) {
        Ok(manifest) => Ok((manifest, ctx.calls.len())),
        Err(err) => {
            let _ = fs::remove_file(ctx.output.join("manifest.json"));
            let _ = fs::remove_file(ctx.output.join("manifest.json.tmp"));
            match err {
                RunFailure::CallRecorded(msg) | RunFailure::SourceChanged(msg) => Err(msg),
                RunFailure::Other(msg) => Err(record_validation_failure(ctx, &msg)),
            }
        }
    }
}

/// This crate's source directory, as utility_workflows.py's `Path(__file__).resolve().parents[1]`:
/// fixed at build time, so a shared or relocated target directory cannot move it.
fn default_component() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn run_main(
    ops: &dyn Ops,
    component: &Path,
    prog: &str,
    args: &[String],
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let usage = usage_line(prog);
    let parsed = match parse_cli(args) {
        Ok(Some(cli)) => cli,
        Ok(None) => {
            let _ = write_stream(out, &format!("{usage}\n\n{HELP}\n"));
            return 0;
        }
        Err(message) => {
            let _ = write_stream(err, &format!("{usage}\n{prog}: error: {message}\n"));
            return 2;
        }
    };
    match run_workflows_with(
        ops,
        &project_evidence,
        component,
        &parsed.output,
        &parsed.fpa,
        parsed.accounting.as_deref(),
        parsed.grants.as_deref(),
        parsed.environment_root.as_deref(),
        &parsed.workflow,
        parsed.timeout,
    ) {
        Ok((_, count)) => {
            let _ = write_stream(
                out,
                &format!("UTILITY WORKFLOWS VERIFIED: {count} successful commands\n"),
            );
            0
        }
        Err(message) => {
            let _ = write_stream(err, &format!("Utility workflows: {message}\n"));
            1
        }
    }
}

fn write_stream(stream: &mut dyn Write, text: &str) -> std::io::Result<()> {
    let payload = if cfg!(windows) {
        text.replace('\n', "\r\n")
    } else {
        text.to_owned()
    };
    stream.write_all(payload.as_bytes())
}

fn main() -> std::process::ExitCode {
    // argv is the user's own command line, decoded as Python decodes sys.argv; it grants nothing.
    // nosemgrep: rust.lang.security.args-os.args-os
    let mut argv = env::args_os();
    let prog = argv
        .next()
        .and_then(|first| {
            Path::new(&first)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "utility_workflows".to_owned());
    let args: Vec<String> = argv.map(|a| pypath::decode_os(&a)).collect();
    let mut out = std::io::stdout().lock();
    let mut err = std::io::stderr().lock();
    let code = run_main(
        &SystemOps,
        &default_component(),
        &prog,
        &args,
        &mut out,
        &mut err,
    );
    std::process::ExitCode::from(u8::try_from(code).unwrap_or(1))
}

#[cfg(test)]
#[path = "../tests/support/utility_workflows_tests.rs"]
mod tests;
